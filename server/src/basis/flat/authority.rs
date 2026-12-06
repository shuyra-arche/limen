//! Real Pend authority on the original Flat and logical range.

use super::{Error, Flat, FlatId, HeldAt};
use crate::{
    basis::pend::{
        BranchRevoker, DerivationSupply, DirectSlot, HOLDING_PINS, HOLDING_TURNS, HoldingAccess,
        HoldingLocator, HoldingSlot, PendPool, RootSupply,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};
use limen_treaty::model::{PageCount, PageRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlatRight {
    Maintain,
    Release,
    Select,
    Hold,
    Transfer,
    Split,
    Merge,
}

/// One root's immutable authority on this Flat and window. A byte grant
/// or a retained reference to the same Flat does not confer this right.
#[derive(Clone, Copy)]
pub struct FlatPermit {
    pub(super) flat: FlatId,
    pub(super) range: PageRange,
    pub(super) right: FlatRight,
}

/// The original Flat constructor's authority to publish independent roots
/// to supplied receiving positions. Ordinary Flat references cannot issue.
pub struct FlatIssuer {
    pub(super) flat: FlatId,
    pub(super) pages: PageCount,
    pub(super) origin: crate::basis::pend::RootRef,
}

impl FlatIssuer {
    pub fn issue(
        &self,
        flat: &Flat,
        receiver: &'static DirectSlot<FlatPermit>,
        range: PageRange,
        right: FlatRight,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, BranchRevoker), Error> {
        let permit = self.permit(flat, range, right)?;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(&flat.slot.state).expect("original Flat issuer");
        receiver.plan_publication(&mut plan);
        self.origin.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check_ordinary(flat, held)?;
            Ok(self.origin.issue(held, receiver, permit)?)
        })?
    }

    /// The original publisher issues a typed record independently of its holding.
    pub fn issue_pooled(
        &self,
        flat: &Flat,
        supply: RootSupply<FlatPermit>,
        range: PageRange,
        right: FlatRight,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, BranchRevoker), Error> {
        let permit = self.permit(flat, range, right)?;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(&flat.slot.state).expect("original Flat issuer");
        self.origin.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check_ordinary(flat, held)?;
            Ok(supply.issue(held, self.origin, permit)?)
        })?
    }

    fn permit(&self, flat: &Flat, range: PageRange, right: FlatRight) -> Result<FlatPermit, Error> {
        if self.flat != flat.id || range.end().get() > self.pages.get() {
            return Err(Error::Scope);
        }
        Ok(FlatPermit {
            flat: self.flat,
            range,
            right,
        })
    }

    fn check_ordinary(&self, flat: &Flat, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = flat.locked(held)?;
        state.check_open()?;
        state.check_ordinary()
    }
}

impl FlatPermit {
    pub(super) fn verify(
        self,
        at: HeldAt,
        range: PageRange,
        right: FlatRight,
    ) -> Result<(), Error> {
        self.verify_range(at.flat, range, right)
    }

    pub(super) fn verify_range(
        self,
        flat: FlatId,
        range: PageRange,
        right: FlatRight,
    ) -> Result<(), Error> {
        if self.flat != flat || self.right != right || !self.range.covers(range) {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl Flat {
    pub(super) fn check_right(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        root: HoldingLocator<FlatPermit>,
        right: FlatRight,
    ) -> Result<(), Error> {
        let state = self.locked(held)?;
        let range = state.original(at)?.range;
        root.resolve(held)?.verify(at, range, right)
    }
}

impl FlatIssuer {
    /// Publish a narrower maintenance grant under the original live grant.
    /// The recipient obtains one independent holding. Revoking an ancestor
    /// still closes the whole descendant chain.
    pub fn derive_maintenance(
        &self,
        flat: &Flat,
        source: HoldingAccess<FlatPermit>,
        receiver: &'static DirectSlot<FlatPermit>,
        range: PageRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, BranchRevoker), Error> {
        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = work.plan();
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.check_maintenance_delivery(flat, held, source)?;
            permit.verify_range(flat.id, range, FlatRight::Maintain)?;
            Ok(receiver.derive(held, source, FlatPermit { range, ..permit })?)
        })?
    }

    /// Derive from the original live branch using its actual edge supply.
    pub fn derive_pooled_maintenance(
        &self,
        flat: &Flat,
        source: HoldingAccess<FlatPermit>,
        pool: &'static PendPool<FlatPermit>,
        receiver: &'static HoldingSlot<FlatPermit>,
        range: PageRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, BranchRevoker), Error> {
        let supply = DerivationSupply::Pool(pool);
        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan(&mut plan)?;
        supply.plan(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.check_maintenance_delivery(flat, held, source)?;
            permit.verify_range(flat.id, range, FlatRight::Maintain)?;
            let receiver = receiver.prepare(held)?;
            Ok(supply.derive(source, held, receiver, FlatPermit { range, ..permit })?)
        })?
    }

    pub(crate) fn plan_maintenance_delivery<'a>(
        &self,
        flat: &'a Flat,
        plan: &mut TurnPlan<'a, '_>,
    ) {
        let _ = plan.insert(&flat.slot.state);
    }

    pub(crate) fn check_maintenance_delivery(
        &self,
        flat: &Flat,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<FlatPermit>,
    ) -> Result<FlatPermit, Error> {
        self.check_ordinary(flat, held)?;
        let permit = source.resolve(held)?;
        if self.flat != flat.id || permit.flat != flat.id || permit.right != FlatRight::Maintain {
            return Err(Error::Scope);
        }
        Ok(permit)
    }
}
