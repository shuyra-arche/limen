//! Admission of the two original uses and the private sending position.

use super::{Binding, BindingId, Error, InterruptSource, Sender, State};
use crate::{
    basis::{
        pend::{CHAIN_TURNS, DeliveryMode, HOLDING_PINS, PreparedUse, role::RolePermit},
        sign::{SignPermit, SignRights, Tick},
    },
    cross::holding::{CAGE_HOLDING_TURNS, HoldingSource, SourceError},
    utils::{
        identity::treaty::Generation,
        sync::treaty::{TurnMode, TurnWorkspace},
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
            self.control
                .role_held(held, control, Self::class())
                .map_err(SourceError::from)?;
            let raise = raise.holding(held)?;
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
                uses: pair.map(|entry| entry.publish(held)),
            };
            *held.access(&self.state).expect("IRQ record") =
                State::Bound(binding, Sender { tick, holding });
            Ok(BindingId(target))
        })?
    }

    /// Publish from an ordinary source worker. This does not claim or
    /// complete a controller interrupt. A raw IRQ handler cannot take Turns.
    pub fn notify(&'static self, id: BindingId, mode: TurnMode) -> Result<(), Error> {
        let (keys, sender) = self.state.acquire(|state| {
            let (binding, sender) = state.lookup(id)?;
            Ok::<_, Error>((binding.keys(), sender.ok_or(Error::Shutting)?))
        })??;
        // The sending position adds one Turn to its already planned chain.
        let mut work = TurnWorkspace::<{ 2 * CHAIN_TURNS + 3 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("IRQ record");
        sender.tick.plan(&mut plan);
        self.sender.plan(&mut plan);
        for key in keys {
            key.plan_admission(&mut plan).map_err(SourceError::from)?;
        }
        plan.acquire(mode, |held| {
            let (_, current) = held.access(&self.state).expect("IRQ record").lookup(id)?;
            let current = current.ok_or(Error::Shutting)?;
            for key in keys {
                key.check_admission(held).map_err(SourceError::from)?;
            }
            current.tick.raise_held(held, current.holding)?;
            Ok(())
        })?
    }
}
