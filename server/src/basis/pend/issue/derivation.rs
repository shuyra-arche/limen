//! Publish one checked child and settle all appointed registration in its Turn.

use super::super::{
    BranchRevoker, Error, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, branch,
};
use crate::{
    basis::qualification::{Receive, Seal},
    metal::sync::treaty::TurnAccess,
};

/// Preparation owns no published authority. The producer fixes its own
/// completion before passing this admission to another owner.
#[must_use]
pub(in crate::basis) struct Derivation<'a, 'turn, Permit: 'static, F> {
    held: &'a mut TurnAccess<'turn>,
    source: HoldingAccess<Permit>,
    narrowed: Permit,
    finish: F,
}

impl<'a, 'turn, Permit, F> Derivation<'a, 'turn, Permit, F>
where
    Permit: Copy + Send + Sync + 'static,
    F: FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>),
{
    pub(in crate::basis) fn new(
        held: &'a mut TurnAccess<'turn>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
        _seal: impl Seal<Permit>,
        finish: F,
    ) -> Self {
        Self {
            held,
            source,
            narrowed,
            finish,
        }
    }

    /// The ordinary typed receiver has no separate receive receipt.
    pub(in crate::basis) fn commit(
        self,
        pool: &'static PendPool<Permit>,
        receiver: &'static HoldingSlot<Permit>,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = receiver.prepare(self.held)?;
        self.commit_at(pool, receiver, |_, holding| holding)
    }

    /// Only the receiving owner can appoint a different receive contract.
    /// Its exact position is checked before the child is published and its
    /// receipt is settled before the result can escape.
    pub(in crate::basis) fn commit_receive<R, E: From<Error>>(
        self,
        pool: &'static PendPool<Permit>,
        prepare: impl FnOnce(&mut TurnAccess<'turn>) -> Result<PreparedPosition, E>,
        receive: impl FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>) -> R,
        _seal: impl Receive,
    ) -> Result<(R, BranchRevoker), E> {
        let receiver = prepare(self.held)?;
        Ok(self.commit_at(pool, receiver, receive)?)
    }

    fn commit_at<R>(
        self,
        pool: &'static PendPool<Permit>,
        receiver: PreparedPosition,
        receive: impl FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>) -> R,
    ) -> Result<(R, BranchRevoker), Error> {
        let held = self.held;
        let (holding, revoker) =
            branch::derive(self.source, held, receiver, self.narrowed, pool)?;
        (self.finish)(held, holding);
        Ok((receive(held, holding), revoker))
    }

    // Private synthetic fixtures exercise the actual Pend transition.
    #[cfg(test)]
    pub(in crate::basis) fn fixture(
        held: &'a mut TurnAccess<'turn>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
        finish: F,
    ) -> Self {
        Self {
            held,
            source,
            narrowed,
            finish,
        }
    }
}
