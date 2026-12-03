//! Use a Tick grant from its installed position, including the current Unit's Cage.

use super::{HoldingSource, execution::Error, holding::CAGE_HOLDING_TURNS};
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        pend::{BranchRevoker, DeliveryMode, DirectSlot, HoldingAccess},
        sign::{SignPermit, SignRights, Tick},
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

impl<const N: usize, Target: Copy + Eq> Tick<N, Target> {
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
            |_, _, held| Ok(held.access(&self.state).expect("Tick").raise()?),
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
            |_, _, held| Ok(held.access(&self.state).expect("Tick").lower()?),
        )
    }

    /// Publish a separately revocable child branch, indexed by the same Tick.
    pub fn derive_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        receiver: &'static DirectSlot<SignPermit>,
        rights: SignRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<SignPermit>, BranchRevoker), Error> {
        self.with_grant(
            source.into(),
            Some(rights),
            mode,
            |plan| receiver.plan_publication(plan),
            |holding, permit, held| Ok(self.derive_held(held, holding, permit, receiver, rights)?),
        )
    }

    /// Install another holding of the same branch in a direct receiver.
    pub fn share_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        receiver: &'static DirectSlot<SignPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<SignPermit>, Error> {
        self.deliver_direct(source.into(), receiver, DeliveryMode::Share, mode)
    }

    /// Move an installed grant to its direct receiver in one Turn.
    pub fn transfer_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, SignPermit>>,
        receiver: &'static DirectSlot<SignPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<SignPermit>, Error> {
        self.deliver_direct(source.into(), receiver, DeliveryMode::Transfer, mode)
    }

    fn deliver_direct(
        &self,
        source: HoldingSource<'_, SignPermit>,
        receiver: &'static DirectSlot<SignPermit>,
        delivery: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<SignPermit>, Error> {
        self.with_grant(
            source,
            None,
            mode,
            |plan| receiver.plan(plan),
            |holding, _, held| Ok(holding.deliver(held, receiver, delivery)?),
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
            |holding, _, held| Ok(destination.deliver(held, holding, delivery)?),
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
        commit: impl FnOnce(
            HoldingAccess<SignPermit>,
            SignPermit,
            &mut TurnAccess<'_>,
        ) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let source = source.discover()?;
        // A pooled child can add both a record and its original pool.
        let mut workspace = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Tick");
        source.plan(&mut plan)?;
        plan_destination(&mut plan);
        plan.acquire(mode, |held| {
            let holding = source.holding(held)?;
            let permit = holding.resolve(held)?;
            held.access(&self.state)
                .expect("Tick")
                .authorize(permit, required.unwrap_or(permit.rights()))?;
            commit(holding, permit, held)
        })?
    }
}
