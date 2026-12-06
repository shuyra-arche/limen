//! Use a Tick grant from its installed position, including the current Unit's Cage.

use super::{
    HoldingSource,
    cage::SourceError,
    holding::{CAGE_AUTHORITY_TURNS, CAGE_HOLDING_TURNS},
};
use crate::{
    basis::{
        cage::{self, CageOwner, LocalHandle, LocalReceive},
        pend::{
            self, BranchRevoker, DeliveryMode, HOLDING_PINS, HoldingAccess, HoldingSlot, PendPool,
        },
        sign::{GrantError, SignPermit, SignRights, Tick, TickError},
    },
    metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

/// Failure of a joint Tick, holding and optional Cage operation. These
/// operations do not require a Unit, Room or execution lifecycle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Tick(TickError),
    Pend(pend::Error),
    Cage(cage::Error),
    Rights,
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<TickError> for Error {
    fn from(error: TickError) -> Self {
        Self::Tick(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<GrantError> for Error {
    fn from(error: GrantError) -> Self {
        match error {
            GrantError::Tick(error) => error.into(),
            GrantError::Pend(error) => error.into(),
            GrantError::Cage(error) => error.into(),
            GrantError::Rights => Self::Rights,
        }
    }
}

impl<const N: usize> Tick<N> {
    /// Publish a notification on the exact Tick named by a held RAISE grant.
    pub fn raise_with_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_grant(
            source.into(),
            Some(SignRights::RAISE),
            mode,
            |_| {},
            |_, held| Ok(held.access(&self.state).expect("Tick").raise()?),
        )
    }

    /// Consume the current notification using an installed LOWER grant.
    pub fn lower_with_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        mode: TurnMode,
    ) -> Result<bool, Error> {
        self.with_grant(
            source.into(),
            Some(SignRights::LOWER),
            mode,
            |_| {},
            |_, held| Ok(held.access(&self.state).expect("Tick").lower()?),
        )
    }

    /// Publish a separately revocable child branch, indexed by the same Tick.
    pub fn derive_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        pool: &'static PendPool<SignPermit>,
        receiver: &'static HoldingSlot<SignPermit>,
        rights: SignRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<SignPermit>, BranchRevoker), Error> {
        let source = source.into().discover()?;
        let mut workspace = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Tick");
        source.plan(&mut plan)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let holding = source.holding(held)?;
            Ok(self.derive_held(held, holding, pool, receiver, rights)?)
        })?
    }

    /// Install another holding of the same branch in a direct receiver.
    pub fn share_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        receiver: &'static HoldingSlot<SignPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<SignPermit>, Error> {
        self.deliver_direct(source.into(), receiver, DeliveryMode::Share, mode)
    }

    /// Move an installed grant to its direct receiver in one Turn.
    pub fn transfer_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        receiver: &'static HoldingSlot<SignPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<SignPermit>, Error> {
        self.deliver_direct(source.into(), receiver, DeliveryMode::Transfer, mode)
    }

    fn deliver_direct(
        &self,
        source: HoldingSource<'_, SignPermit>,
        receiver: &'static HoldingSlot<SignPermit>,
        delivery: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<SignPermit>, Error> {
        self.with_grant(
            source,
            None,
            mode,
            |plan| receiver.plan(plan),
            |holding, held| {
                let receiver = receiver.prepare(held)?;
                Ok(holding.deliver_to(held, receiver, delivery)?)
            },
        )
    }

    /// Share a grant with a reserved Cage receiver; both holders name one branch.
    pub fn share_permit_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_to_cage(source.into(), owner, receive, DeliveryMode::Share, mode)
    }

    /// Transfer a grant to a reserved Cage receiver and retire its old position.
    pub fn transfer_permit_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_to_cage(source.into(), owner, receive, DeliveryMode::Transfer, mode)
    }

    fn deliver_to_cage(
        &self,
        source: HoldingSource<'_, SignPermit>,
        owner: &CageOwner,
        receive: LocalReceive,
        delivery: DeliveryMode,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let destination = owner.delivery(receive)?;
        self.with_grant(
            source,
            None,
            mode,
            |plan| destination.plan(plan),
            |holding, held| Ok(destination.deliver(held, holding, delivery)?),
        )
    }

    // Source discovery can race Cage rotation or Pend revocation. Check the
    // exact binding, position, grant ancestors and Tick generation together
    // before changing the level, publishing a child or delivering a holding.
    fn with_grant<'tick, R>(
        &'tick self,
        source: HoldingSource<'_, SignPermit>,
        required: Option<SignRights>,
        mode: TurnMode,
        plan_destination: impl FnOnce(&mut TurnPlan<'tick, '_>),
        commit: impl FnOnce(HoldingAccess<SignPermit>, &mut TurnAccess<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let source = source.discover()?;
        // These operations join the Tick and an optional receiving position,
        // but never allocate or return a child or use edge.
        let mut workspace = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 2 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Tick");
        source.plan_authority(&mut plan)?;
        plan_destination(&mut plan);
        plan.acquire(mode, |held| {
            let holding = source.holding(held)?;
            let permit = holding.resolve(held)?;
            held.access(&self.state)
                .expect("Tick")
                .authorize(permit, required.unwrap_or(permit.rights()))?;
            commit(holding, held)
        })?
    }
}
