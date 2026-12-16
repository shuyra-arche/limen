//! Original offer, group admission, joint publication and sender history.
use super::{Consent, IssueId, MAX_RECEIVERS, ReceiveId};
use crate::basis::pend::{Error, Founding, HoldingAccess, PendPool, RootReceipt, RootRef};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};
use core::ptr;

enum IssueRecord<Source, Permit, const N: usize> {
    Vacant,
    Offered {
        source: Source,
        permits: [Permit; N],
    },
    Published {
        source: Source,
        permits: [Permit; N],
        receipts: [ReceiveId; N],
    },
}

struct IssuerState<Source, Permit, const N: usize> {
    owned: bool,
    generation: Option<Generation>,
    record: IssueRecord<Source, Permit, N>,
}

/// The actual domain's preallocated request and result position. Its
/// unique Issuer token stays with the domain authorized to mint its roots.
pub struct OfferSlot<Source, Permit, const N: usize>(TurnLock<IssuerState<Source, Permit, N>>);

impl<Source, Permit, const N: usize> OfferSlot<Source, Permit, N> {
    pub const fn new() -> Self {
        Self(TurnLock::new(IssuerState {
            owned: false,
            generation: None,
            record: IssueRecord::Vacant,
        }))
    }

    /// The unique issuer is appointed with actual shared record supply.
    pub fn claim(
        &'static self,
        supply: &'static PendPool<Permit>,
    ) -> Result<Issuer<Source, Permit, N>, Error>
    where
        Source: 'static,
        Permit: 'static,
    {
        self.0.acquire(|state| {
            if state.owned {
                return Err(Error::Installed);
            }
            state.owned = true;
            Ok(Issuer {
                position: self,
                supply,
            })
        })?
    }
}

impl<Source, Permit, const N: usize> Default for OfferSlot<Source, Permit, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// A unique issuing owner, never recovered from an offer or its receipt.
pub struct Issuer<Source: 'static, Permit: 'static, const N: usize> {
    position: &'static OfferSlot<Source, Permit, N>,
    supply: &'static PendPool<Permit>,
}

/// An offer identifies one fixed source and ordered list of typed permits.
/// Observing these terms confers no root holding and cannot publish them.
#[derive(Clone, Copy)]
pub struct Offer<Source: 'static, Permit: 'static, const N: usize> {
    position: &'static OfferSlot<Source, Permit, N>,
    id: IssueId,
}

impl<Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync, const N: usize>
    Issuer<Source, Permit, N>
{
    /// Resume the original offer or terminal decision from resident state.
    pub fn resume(&self) -> Result<Option<Offer<Source, Permit, N>>, Error> {
        Ok(self.position.0.acquire(|state| {
            (!matches!(state.record, IssueRecord::Vacant))
                .then(|| self.offer_at(state.generation.expect("original issue generation")))
        })?)
    }

    fn offer_at(&self, generation: Generation) -> Offer<Source, Permit, N> {
        Offer {
            position: self.position,
            id: IssueId {
                slot: ptr::from_ref(self.position).addr(),
                generation,
            },
        }
    }

    pub(in crate::basis) fn offer(
        &self,
        source: Source,
        permits: [Permit; N],
    ) -> Result<Offer<Source, Permit, N>, Error> {
        self.position.0.acquire(|state| {
            if let IssueRecord::Offered {
                source: original,
                permits: terms,
            } = &state.record
                && *original == source
                && *terms == permits
            {
                return Ok(self.offer_at(state.generation.expect("existing issue generation")));
            }
            self.begin_offer(state, source, permits)
        })?
    }

    pub(in crate::basis) fn plan_offer(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.position.0).map_err(|_| Error::Protection)
    }

    /// A constructor can resume only the offer it recorded in the original
    /// joint Turn. Equal terms from a different private supply are insufficient.
    pub(in crate::basis) fn begin_offer_locked(
        &self,
        held: &mut TurnAccess<'_>,
        source: Source,
        permits: [Permit; N],
    ) -> Result<Offer<Source, Permit, N>, Error> {
        self.begin_offer(
            held.access(&self.position.0).ok_or(Error::Protection)?,
            source,
            permits,
        )
    }

    fn begin_offer(
        &self,
        state: &mut IssuerState<Source, Permit, N>,
        source: Source,
        permits: [Permit; N],
    ) -> Result<Offer<Source, Permit, N>, Error> {
        if N == 0 {
            return Err(Error::Receiver);
        }
        if N > MAX_RECEIVERS {
            return Err(Error::Capacity);
        }
        if !matches!(state.record, IssueRecord::Vacant) {
            return Err(Error::Installed);
        }
        let generation = Generation::next(state.generation).ok_or(Error::IdentityExhausted)?;
        state.generation = Some(generation);
        state.record = IssueRecord::Offered { source, permits };
        Ok(self.offer_at(generation))
    }

    pub fn withdraw(&self, offer: Offer<Source, Permit, N>) -> Result<(), Error> {
        self.check_owner(offer)?;
        self.position.0.acquire(|state| {
            offer.check(state)?;
            if !matches!(state.record, IssueRecord::Offered { .. }) {
                return Err(Error::Receiver);
            }
            state.record = IssueRecord::Vacant;
            Ok(())
        })?
    }

    /// Original issuer history is independent of each receiver's receipt.
    pub fn acknowledge(
        &self,
        offer: Offer<Source, Permit, N>,
        receipts: [ReceiveId; N],
    ) -> Result<(), Error> {
        self.check_owner(offer)?;
        self.position.0.acquire(|state| {
            offer.check(state)?;
            if !matches!(state.record, IssueRecord::Published { receipts: actual, .. } if actual == receipts) {
                return Err(Error::Receiver);
            }
            state.record = IssueRecord::Vacant;
            Ok(())
        })?
    }

    pub(in crate::basis) fn check_owner(
        &self,
        offer: Offer<Source, Permit, N>,
    ) -> Result<(), Error> {
        if !ptr::eq(offer.position, self.position) {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(in crate::basis) fn plan_history(
        &self,
        offer: Offer<Source, Permit, N>,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.check_owner(offer)?;
        plan.insert(&self.position.0).map_err(|_| Error::Protection)
    }

    /// Only the issuer history is needed. Reuse or retirement of any receiver
    /// must never turn an exact historical reply into a new installation.
    pub(in crate::basis) fn replay(
        &self,
        held: &mut TurnAccess<'_>,
        offer: Offer<Source, Permit, N>,
        accepted: &[Consent<Source, Permit>; N],
    ) -> Result<[ReceiveId; N], Error> {
        self.check_owner(offer)?;
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        offer.check(state)?;
        let IssueRecord::Published { receipts, .. } = &state.record else {
            return Err(Error::Receiver);
        };
        for (index, consent) in accepted.iter().enumerate() {
            if !consent.matches_role(offer.id, index) || consent.id() != receipts[index] {
                return Err(Error::Receiver);
            }
        }
        Ok(*receipts)
    }

    /// Include the issuer and all exact independent receiver Turns. Add
    /// any resource- and authorization-owner Turns to this same plan.
    pub(in crate::basis) fn plan(
        &self,
        offer: Offer<Source, Permit, N>,
        accepted: &[Consent<Source, Permit>; N],
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.plan_history(offer, plan)?;
        self.supply.plan_publication(plan);
        for (index, consent) in accepted.iter().enumerate() {
            check_group_member(offer.id, consent, &accepted[..index])?;
            consent.plan_position(plan)?;
        }
        Ok(())
    }

    /// Check exact source-owned terms and live target consent before any
    /// resource or receiver is published. A Held root resolves only for
    /// the original source and IssueId subsequently recorded by its domain.
    pub(in crate::basis) fn preflight<'turn, 'held>(
        &self,
        held: &'turn mut TurnAccess<'held>,
        offer: Offer<Source, Permit, N>,
        source: Source,
        permits: [Permit; N],
        accepted: [Consent<Source, Permit>; N],
    ) -> Result<PreparedIssue<'turn, 'held, Source, Permit, N>, Error> {
        self.check_owner(offer)?;
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        offer.check(state)?;
        if !matches!(state.record, IssueRecord::Offered { source: actual, permits: actual_permits } if actual == source && permits == actual_permits)
        {
            return Err(Error::Receiver);
        }

        for (index, consent) in accepted.iter().enumerate() {
            check_group_member(offer.id, consent, &accepted[..index])?;
            consent.check_publication(held, source, permits[index])?;
        }
        self.supply.check_publications(held, N)?;
        Ok(PreparedIssue {
            supply: self.supply,
            offer,
            source,
            permits,
            accepted,
            held,
        })
    }
}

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

/// Check the fixed offer, role and receiver position for this member only.
/// Planning and preflight interleave this check with their own per-member
/// operations; a later shape error must not move ahead of an earlier error.
fn check_group_member<Source, Permit>(
    issue: IssueId,
    consent: &Consent<Source, Permit>,
    earlier: &[Consent<Source, Permit>],
) -> Result<(), Error> {
    if !consent.matches_role(issue, earlier.len())
        || earlier.iter().any(|other| consent.same_position(other))
    {
        return Err(Error::Receiver);
    }
    Ok(())
}

impl<Source: Copy, Permit: Copy, const N: usize> Offer<Source, Permit, N> {
    pub fn id(self) -> IssueId {
        self.id
    }

    pub(in crate::basis) fn plan_record(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.position.0).map_err(|_| Error::Protection)
    }

    pub(in crate::basis) fn pending(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        Ok(state.generation == Some(self.id.generation)
            && matches!(state.record, IssueRecord::Offered { .. }))
    }

    fn check(&self, state: &IssuerState<Source, Permit, N>) -> Result<(), Error> {
        if state.generation != Some(self.id.generation)
            || matches!(state.record, IssueRecord::Vacant)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub fn terms(self, index: usize) -> Result<(Source, Permit), Error> {
        self.position
            .0
            .acquire(|state| self.terms_locked(state, index))?
    }

    fn terms_locked(
        &self,
        state: &IssuerState<Source, Permit, N>,
        index: usize,
    ) -> Result<(Source, Permit), Error> {
        self.check(state)?;
        let (source, permits) = match &state.record {
            IssueRecord::Offered { source, permits }
            | IssueRecord::Published {
                source, permits, ..
            } => (source, permits),
            IssueRecord::Vacant => unreachable!("checked original offer"),
        };
        Ok((*source, *permits.get(index).ok_or(Error::Receiver)?))
    }

    /// Read source-side delivery history without reissuing any hold.
    pub fn receipt(self) -> Result<Option<[ReceiveId; N]>, Error> {
        self.position.0.acquire(|state| {
            self.check(state)?;
            Ok(match state.record {
                IssueRecord::Published { receipts, .. } => Some(receipts),
                _ => None,
            })
        })?
    }
}

impl<Source: Copy + Eq, Permit: Copy + Eq, const N: usize> Offer<Source, Permit, N> {
    /// Check a receiver's terms under the original offer Turn before it records consent.
    pub(super) fn check_consent(
        self,
        held: &mut TurnAccess<'_>,
        index: usize,
        source: Source,
        permit: Permit,
    ) -> Result<(), Error> {
        let state = held.access(&self.position.0).expect("original offer Turn");
        if !matches!(state.record, IssueRecord::Offered { .. })
            || self.terms_locked(state, index)? != (source, permit)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn record_publication(
        self,
        held: &mut TurnAccess<'_>,
        source: Source,
        permits: [Permit; N],
        receipts: [ReceiveId; N],
    ) {
        let state = held.access(&self.position.0).expect("joint issuer Turn");
        assert!(self.check(state).is_ok());
        assert!(matches!(state.record,
            IssueRecord::Offered { source: actual, permits: original }
                if actual == source && original == permits));
        state.record = IssueRecord::Published {
            source,
            permits,
            receipts,
        };
    }
}

#[cfg(test)]
impl<Source, Permit, const N: usize> OfferSlot<Source, Permit, N> {
    pub(super) fn exhaust_generation_for_test(&self) -> Result<(), Error> {
        Ok(self
            .0
            .acquire(|state| state.generation = Some(Generation::LAST))?)
    }
}
