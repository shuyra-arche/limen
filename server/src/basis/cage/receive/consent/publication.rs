//! Joint publication of both receipts and the actual resource.
use super::{Consent, IssueId, Offer, ReceiveId};
use crate::basis::pend::{Error, Founding, HoldingAccess, PendPool, RootReceipt, RootRef};
use crate::metal::sync::treaty::TurnAccess;

pub(in crate::basis) struct ReceiveSeal(());

/// Preflighted group for this joint Turn. Finish it in the domain's real
/// resource commit, with no intervening mutations to the checked owners.
pub(in crate::basis) struct PreparedIssue<
    'turn,
    'held,
    Source: 'static,
    Permit: 'static,
    const N: usize,
> {
    supply: &'static PendPool<Permit>,
    offer: Offer<Source, Permit, N>,
    source: Source,
    permits: [Permit; N],
    accepted: [Consent<Source, Permit>; N],
    held: &'turn mut TurnAccess<'held>,
}

impl<'held, Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync, const N: usize>
    PreparedIssue<'_, 'held, Source, Permit, N>
{
    /// Install every sibling root through the actual Origin's founding group.
    pub(in crate::basis) fn publish_founding<R>(
        self,
        founding: &mut Founding<Permit>,
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId, [HoldingAccess<Permit>; N]) -> R,
    ) -> ([ReceiveId; N], R) {
        let roots = core::array::from_fn(|index| {
            let accepted = self.accepted[index];
            let destination = accepted
                .prepare_holding(self.held)
                .expect("preflighted consenting position");
            founding.install_at(
                self.held,
                self.supply,
                destination,
                self.permits[index],
                ReceiveSeal(()),
            )
        });
        self.complete(roots, publish_resource)
    }

    fn complete<R>(
        self,
        roots: [RootReceipt<Permit>; N],
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId, [HoldingAccess<Permit>; N]) -> R,
    ) -> ([ReceiveId; N], R) {
        let held = self.held;
        let receipts = self.accepted.map(|accepted| accepted.id());
        for (index, receipt) in roots.into_iter().enumerate() {
            self.accepted[index].record_publication(held, self.source, receipt);
        }
        self.offer
            .record_publication(held, self.source, self.permits, receipts);
        (
            receipts,
            publish_resource(held, self.offer.id(), roots.map(|root| root.holding())),
        )
    }
}

impl<'held, Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync>
    PreparedIssue<'_, 'held, Source, Permit, 1>
{
    /// Additional consent issuance has one actual independent root. The
    /// source's qualification and receiving qualification are both required.
    pub(in crate::basis) fn publish<R>(
        self,
        origin: RootRef,
        seal: impl crate::basis::qualification::Issue<Permit>,
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId, [HoldingAccess<Permit>; 1]) -> R,
    ) -> Result<([ReceiveId; 1], R), Error> {
        let destination = self.accepted[0].prepare_holding(self.held)?;
        let root = origin.issue_received(
            self.held,
            self.supply,
            destination,
            self.permits[0],
            seal,
            ReceiveSeal(()),
        )?;
        Ok(self.complete([root], publish_resource))
    }
}

impl<'turn, 'held, Source, Permit, const N: usize> PreparedIssue<'turn, 'held, Source, Permit, N> {
    pub(super) fn from_preflight(
        supply: &'static PendPool<Permit>,
        offer: Offer<Source, Permit, N>,
        source: Source,
        permits: [Permit; N],
        accepted: [Consent<Source, Permit>; N],
        held: &'turn mut TurnAccess<'held>,
    ) -> Self {
        Self {
            supply,
            offer,
            source,
            permits,
            accepted,
            held,
        }
    }
}
