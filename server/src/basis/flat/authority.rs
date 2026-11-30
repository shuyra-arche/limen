//! Real Pend authority on the original Flat and logical range.

use super::{Error, Flat, FlatId, HeldAt};
use crate::{
    basis::pend::{BranchRevoker, DirectSlot, HoldingAccess, HoldingLocator},
    metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};
use limen_treaty::model::{PageCount, PageRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlatRight {
    Maintain,
    Release,
    Delete,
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
        if self.flat != flat.id
            || range.end().get() > self.pages.get()
            || right == FlatRight::Delete
        {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&flat.slot.state).expect("original Flat issuer");
        #[cfg(limen_cooperative)]
        receiver.plan_publication(&mut plan);
        #[cfg(not(limen_cooperative))]
        receiver.plan(&mut plan);
        let permit = FlatPermit {
            flat: self.flat,
            range,
            right,
        };
        plan.acquire(mode, |held| {
            let state = flat.locked(held)?;
            state.check_open()?;
            state.check_ordinary()?;
            Ok(receiver.publish(held, permit)?)
        })?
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
