//! Admission of the two original uses and the private sending position.

use super::{Binding, BindingId, Error, InterruptSource, Sender, State};
use crate::{
    basis::{
        pend::{
            DeliveryMode, HOLDING_PINS, HoldingAccess, PreparedUse, Registration, role::RolePermit,
        },
        sign::{SignPermit, SignRights, Tick},
    },
    cross::holding::{CAGE_HOLDING_TURNS, HoldingSource, SourceError},
    utils::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};

impl<const N: usize> InterruptSource<N> {
    /// The caller supplies both actual holdings. A local handle, if used,
    /// is revalidated with its Cage in the publication Turn.
    pub fn bind<'a>(
        &'static self,
        control: impl Into<HoldingSource<'a, RolePermit>>,
        tick: &'static Tick<N>,
        raise: impl Into<HoldingSource<'a, SignPermit>>,
        mode: TurnMode,
    ) -> Result<BindingId, Error> {
        let control = control.into().discover()?;
        let raise = raise.into().discover()?;
        // Each source can add a Unit and Cage. Also join role custody,
        // the source record, the Tick and the source's sending position.
        let mut work = TurnWorkspace::<{ 2 * CAGE_HOLDING_TURNS + 4 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("IRQ record");
        self.control.plan_role(&mut plan);
        self.sender.plan(&mut plan);
        tick.plan(&mut plan);
        control.plan(&mut plan)?;
        raise.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let control = control.holding(held)?;
            let raise = raise.holding(held)?;
            self.bind_held(held, control, tick, raise)
        })?
    }

    pub(super) fn bind_held(
        &'static self,
        held: &mut TurnAccess<'_>,
        control: HoldingAccess<RolePermit>,
        tick: &'static Tick<N>,
        raise: HoldingAccess<SignPermit>,
    ) -> Result<BindingId, Error> {
        self.control
            .role_held(held, control, Self::class())
            .map_err(SourceError::from)?;
        tick.authorize_held(held, raise, Some(SignRights::RAISE))?;
        let State::Vacant(previous) = held.access(&self.state).expect("IRQ record") else {
            return Err(Error::Occupied);
        };
        let generation = Generation::next(*previous).ok_or(Error::Exhausted)?;
        let target = self.target(generation);
        // The permit types force distinct branch indices, but both
        // indices can still draw their material from one shared pool.
        let pair = [
            control
                .prepare_use(held, target)
                .map_err(SourceError::from)?,
            raise.prepare_use(held, target).map_err(SourceError::from)?,
        ];
        PreparedUse::check_group(held, pair.iter()).map_err(SourceError::from)?;

        // Last fallible operation. The position is private, even if
        // the caller's original permit also includes LISTEN or LOWER.
        let holding = raise
            .deliver(held, &self.sender, DeliveryMode::Share)
            .map_err(SourceError::from)?;
        let binding = Binding {
            generation,
            hardware: super::Hardware::EMPTY,
            uses: pair.map(|entry| entry.publish(held)),
        };
        *held.access(&self.state).expect("IRQ record") =
            State::Bound(binding, Sender { tick, holding });
        Ok(BindingId(target))
    }

    pub(super) fn live(&self, id: BindingId) -> Result<([Registration; 2], Sender<N>), Error> {
        self.state.acquire(|state| {
            let (binding, sender) = state.lookup(id)?;
            Ok((binding.keys(), sender.ok_or(Error::Shutting)?))
        })?
    }

    pub(super) fn plan_live(
        &'static self,
        plan: &mut TurnPlan<'_, '_>,
        keys: [Registration; 2],
        sender: Sender<N>,
    ) -> Result<(), Error> {
        plan.insert(&self.state).expect("IRQ record");
        sender.tick.plan(plan);
        self.sender.plan(plan);
        for key in keys {
            key.plan_admission(plan).map_err(SourceError::from)?;
        }
        Ok(())
    }

    pub(super) fn check_live(
        &self,
        held: &mut TurnAccess<'_>,
        id: BindingId,
        keys: [Registration; 2],
    ) -> Result<Sender<N>, Error> {
        let (b, sender) = held.access(&self.state).expect("IRQ record").lookup(id)?;
        let sender = sender.ok_or(Error::Shutting)?;
        if b.keys() != keys {
            return Err(Error::Stale);
        }
        for key in keys {
            key.check_admission(held).map_err(SourceError::from)?;
        }
        sender
            .tick
            .authorize_held(held, sender.holding, Some(SignRights::RAISE))?;
        Ok(sender)
    }
}
