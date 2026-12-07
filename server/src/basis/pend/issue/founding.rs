//! Lexical publication of an exact Origin's complete founding group.

use core::marker::PhantomData;

use super::super::{
    BranchRevoker, HoldingAccess, PendPool, PreparedPosition, RootReceipt, RootRef, RootSupply,
};
use crate::{
    basis::qualification::{Publication, Receive},
    metal::sync::treaty::TurnAccess,
};

/// Only borrowed within Cage's complete publication. The caller cannot
/// construct, copy, extract the Origin from, or retain this group.
pub(in crate::basis) struct Founding<Permit> {
    origin: RootRef,
    count: usize,
    next: usize,
    permit: PhantomData<fn() -> Permit>,
}

impl<Permit: Copy + Send + Sync + 'static> Founding<Permit> {
    pub(in crate::basis) fn install(
        &mut self,
        held: &mut TurnAccess<'_>,
        supply: RootSupply<Permit>,
        permit: Permit,
    ) -> (HoldingAccess<Permit>, BranchRevoker) {
        assert!(self.next < self.count);
        let result = supply
            .install(held, self.origin, permit)
            .expect("preflighted founding supply");
        self.attach(held, result.0);
        result
    }

    pub(in crate::basis) fn install_at(
        &mut self,
        held: &mut TurnAccess<'_>,
        supply: &'static PendPool<Permit>,
        receiver: PreparedPosition,
        permit: Permit,
        _seal: impl Receive,
    ) -> RootReceipt<Permit> {
        assert!(self.next < self.count);
        let receipt = supply
            .issue_root_receipt(held, receiver, permit, self.origin)
            .expect("preflighted founding receiver and supply");
        self.attach(held, receipt.holding());
        receipt
    }

    fn attach(&mut self, held: &mut TurnAccess<'_>, holding: HoldingAccess<Permit>) {
        self.origin.attach_initial(held, holding, self.next);
        self.next += 1;
    }

    pub(in crate::basis) fn check_complete(&self) {
        assert_eq!(self.next, self.count, "complete founding group");
    }
}

impl RootRef {
    /// Cage already admitted the full group and committed the object under
    /// this Turn. Founding must finish without ordinary business refusal.
    pub(in crate::basis) fn found<Permit: Copy + Send + Sync + 'static, R>(
        self,
        held: &mut TurnAccess<'_>,
        count: usize,
        _seal: impl Publication,
        publish: impl FnOnce(&mut TurnAccess<'_>, &mut Founding<Permit>) -> R,
    ) -> R {
        self.complete_founding(held, count, publish)
    }

    fn complete_founding<Permit: Copy + Send + Sync + 'static, R>(
        self,
        held: &mut TurnAccess<'_>,
        count: usize,
        publish: impl FnOnce(&mut TurnAccess<'_>, &mut Founding<Permit>) -> R,
    ) -> R {
        self.check_founding(held, count);
        let mut group = Founding {
            origin: self,
            count,
            next: 0,
            permit: PhantomData,
        };
        let result = publish(held, &mut group);
        group.check_complete();
        result
    }

    #[cfg(test)]
    pub(in crate::basis) fn fixture_found<Permit: Copy + Send + Sync + 'static, R>(
        self,
        held: &mut TurnAccess<'_>,
        count: usize,
        publish: impl FnOnce(&mut TurnAccess<'_>, &mut Founding<Permit>) -> R,
    ) -> R {
        self.complete_founding(held, count, publish)
    }
}
