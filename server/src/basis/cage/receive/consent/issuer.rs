//! Original offer, group admission, joint publication and sender history.
use super::position::Issued;
use super::{Consent, IssueId, MAX_RECEIVERS, Outcome, Receive, ReceiveId, State, Use, reserve};
use crate::basis::pend::{Error, Founding, HoldingAccess, PendPool, RootRef};
use crate::utils::{
    identity::treaty::{Generation, Location},
    sync::treaty::{TurnAccess, TurnPlan, TurnScope},
};
use core::ptr;

#[derive(Clone, Copy)]
pub struct Batch<S, P, const N: usize> {
    source: S,
    permits: [P; N],
}
pub struct Delivered<S, P, const N: usize> {
    batch: Batch<S, P, N>,
    receipts: [ReceiveId; N],
}
type IssuerState<S, P, const N: usize> = State<Batch<S, P, N>, Delivered<S, P, N>>;
pub type Group<S, P, const N: usize> = Receive<Batch<S, P, N>, Delivered<S, P, N>>;

impl<Source, Permit, const N: usize> Group<Source, Permit, N> {
    /// The unique issuer is appointed with actual shared record supply.
    pub fn claim(
        &'static self,
        supply: &'static PendPool<Permit>,
    ) -> Result<Issuer<Source, Permit, N>, Error>
    where
        Source: 'static,
        Permit: 'static,
    {
        self.appoint(())?;
        Ok(Issuer {
            position: self,
            supply,
        })
    }
}

/// A unique issuing owner, never recovered from an offer or its receipt.
pub struct Issuer<Source: 'static, Permit: 'static, const N: usize> {
    position: &'static Group<Source, Permit, N>,
    supply: &'static PendPool<Permit>,
}

/// An offer identifies one fixed source and ordered list of typed permits.
/// Observing these terms confers no root holding and cannot publish them.
pub type Offer<Source, Permit, const N: usize> = Issued<Location<Group<Source, Permit, N>>>;

impl<Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync, const N: usize>
    Issuer<Source, Permit, N>
{
    /// Resume the original offer or terminal decision from resident state.
    pub fn resume(&self) -> Result<Option<Offer<Source, Permit, N>>, Error> {
        Ok(self.position.0.acquire(|state| {
            (!matches!(state.state, Outcome::Vacant))
                .then(|| self.offer_at(state.generation.expect("original issue generation")))
        })?)
    }

    fn offer_at(&self, generation: Generation) -> Offer<Source, Permit, N> {
        Offer::at(self.position, generation, ())
    }

    /// Offer terms may be ordinary public values. Only their checked
    /// issuer may associate them with a new offer or resume that offer.
    pub(in crate::basis) fn offer(
        &self,
        source: Source,
        permits: [Permit; N],
        _: impl crate::basis::qualification::Issue<Permit>,
    ) -> Result<Offer<Source, Permit, N>, Error> {
        self.position.0.acquire(|state| {
            if let Outcome::Pending(Batch {
                source: original,
                permits: terms,
            }) = &state.state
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
    pub(in crate::basis) fn begin_offer_locked<Object>(
        &self,
        held: &mut TurnAccess<'_>,
        source: Source,
        permits: [Permit; N],
        _: impl crate::basis::qualification::Founding<Object, Permit>,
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
        let generation = reserve(state, Batch { source, permits })?;
        Ok(self.offer_at(generation))
    }

    pub fn withdraw(&self, offer: Offer<Source, Permit, N>) -> Result<(), Error> {
        self.check_owner(offer)?;
        self.position.0.acquire(|state| {
            offer.check(state)?;
            if !matches!(state.state, Outcome::Pending(_)) {
                return Err(Error::Receiver);
            }
            state.state = Outcome::Vacant;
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
            if !matches!(state.state, Outcome::Ready(Delivered{ receipts: actual, .. }) if actual == receipts) {
                return Err(Error::Receiver);
            }
            assert!(state.state.forget(|_|None));
            Ok(())
        })?
    }

    pub(in crate::basis) fn check_owner(
        &self,
        offer: Offer<Source, Permit, N>,
    ) -> Result<(), Error> {
        if !ptr::eq(offer.position.storage, self.position) {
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
        let Outcome::Ready(Delivered { receipts, .. }) = &state.state else {
            return Err(Error::Receiver);
        };
        for (index, consent) in accepted.iter().enumerate() {
            if !consent.matches_role(offer.id(), index) || consent.id() != receipts[index] {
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
            check_group_member(offer.id(), consent, &accepted[..index])?;
            consent.plan_position(plan)?;
        }
        Ok(())
    }

    /// Check exact source-owned terms and live target consent before any
    /// resource or receiver is published. A Held root resolves only for
    /// the original source and IssueId subsequently recorded by its domain.
    pub(in crate::basis) fn preflight<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        offer: Offer<Source, Permit, N>,
        source: Source,
        permits: [Permit; N],
        accepted: [Consent<Source, Permit>; N],
    ) -> Result<PreparedIssue<'held, Source, Permit, N>, Error> {
        self.check_owner(offer)?;
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        offer.check(state)?;
        if !matches!(state.state, Outcome::Pending(Batch{ source: actual, permits: actual_permits }) if actual == source && permits == actual_permits)
        {
            return Err(Error::Receiver);
        }

        for (index, consent) in accepted.iter().enumerate() {
            check_group_member(offer.id(), consent, &accepted[..index])?;
            consent.check_publication(held)?;
        }
        self.supply.check_publications(held, N)?;
        Ok(PreparedIssue {
            supply: self.supply,
            offer,
            accepted,
            _turn: TurnScope::new(held),
        })
    }
}

pub(in crate::basis) struct ReceiveSeal(pub(super) ());

/// Preflighted group for this joint Turn. Finish it in the domain's real
/// resource commit, with no intervening mutations to the checked owners.
pub(in crate::basis) struct PreparedIssue<'held, Source: 'static, Permit: 'static, const N: usize> {
    supply: &'static PendPool<Permit>,
    offer: Offer<Source, Permit, N>,
    accepted: [Consent<Source, Permit>; N],
    _turn: TurnScope<'held>,
}

impl<'held, Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync, const N: usize>
    PreparedIssue<'held, Source, Permit, N>
{
    /// Install every sibling root through the actual Origin's founding group.
    pub(in crate::basis) fn publish_founding<R>(
        self,
        held: &mut TurnAccess<'held>,
        founding: &mut Founding<Permit>,
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId, [HoldingAccess<Permit>; N]) -> R,
    ) -> ([ReceiveId; N], R) {
        let roots = core::array::from_fn(|index| {
            let accepted = self.accepted[index];
            let permit = self.offer.member(held, index);
            let destination = accepted
                .prepare_holding(held)
                .expect("preflighted consenting position");
            founding
                .install_at(held, self.supply, destination, permit, ReceiveSeal(()))
                .0
        });
        self.complete(held, roots, publish_resource)
    }

    fn complete<R>(
        self,
        held: &mut TurnAccess<'held>,
        roots: [HoldingAccess<Permit>; N],
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId, [HoldingAccess<Permit>; N]) -> R,
    ) -> ([ReceiveId; N], R) {
        let receipts = self.accepted.map(|accepted| accepted.id());
        let source = self.offer.record_publication(held, receipts);
        for (index, receipt) in roots.into_iter().enumerate() {
            self.accepted[index].record_publication(held, source, receipt);
        }
        (receipts, publish_resource(held, self.offer.id(), roots))
    }
}

impl<'held, Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync>
    PreparedIssue<'held, Source, Permit, 1>
{
    /// Additional consent issuance has one actual independent root. The
    /// source's qualification and receiving qualification are both required.
    pub(in crate::basis) fn publish<R>(
        self,
        held: &mut TurnAccess<'held>,
        origin: RootRef,
        seal: impl crate::basis::qualification::Issue<Permit>,
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId, [HoldingAccess<Permit>; 1]) -> R,
    ) -> Result<([ReceiveId; 1], R), Error> {
        let destination = self.accepted[0].prepare_holding(held)?;
        let permit = self.offer.member(held, 0);
        let root = origin.issue_received(
            held,
            self.supply,
            destination,
            permit,
            seal,
            ReceiveSeal(()),
        )?;
        Ok(self.complete(held, [root], publish_resource))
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
        IssueId::at(self.position.storage, self.position.generation)
    }

    pub(in crate::basis) fn plan_record(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.position.storage.0)
            .map_err(|_| Error::Protection)
    }

    pub(in crate::basis) fn pending(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let state = held
            .access(&self.position.storage.0)
            .ok_or(Error::Protection)?;
        Ok(state.generation == Some(self.position.generation)
            && matches!(state.state, Outcome::Pending(_)))
    }

    fn check(&self, state: &IssuerState<Source, Permit, N>) -> Result<(), Error> {
        if state.occupied_generation() != Some(self.position.generation) {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub fn terms(self, index: usize) -> Result<(Source, Permit), Error> {
        self.position
            .storage
            .0
            .acquire(|state| self.terms_locked(state, index))?
    }

    fn terms_locked(
        &self,
        state: &IssuerState<Source, Permit, N>,
        index: usize,
    ) -> Result<(Source, Permit), Error> {
        self.check(state)?;
        let batch = match state.state.use_result() {
            Some(Use::Pending(batch)) | Some(Use::Ready(Delivered { batch, .. })) => batch,
            None => return Err(Error::Receiver),
        };
        Ok((
            batch.source,
            *batch.permits.get(index).ok_or(Error::Receiver)?,
        ))
    }

    /// Read source-side delivery history without reissuing any hold.
    pub fn receipt(self) -> Result<Option<[ReceiveId; N]>, Error> {
        self.position.storage.0.acquire(|state| {
            self.check(state)?;
            Ok(match state.state.use_result() {
                Some(Use::Ready(Delivered { receipts, .. })) => Some(*receipts),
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
        let state = held
            .access(&self.position.storage.0)
            .expect("original offer Turn");
        if !matches!(state.state, Outcome::Pending(_))
            || self.terms_locked(state, index)? != (source, permit)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    /// The checked offer remains under its original Turn. Use its terms
    /// directly, including when the caller supplied equivalent values.
    fn member(self, held: &mut TurnAccess<'_>, index: usize) -> Permit {
        let state = held
            .access(&self.position.storage.0)
            .expect("joint issuer Turn");
        assert!(self.check(state).is_ok());
        state.state.pending().expect("preflighted offer").permits[index]
    }

    fn record_publication(self, held: &mut TurnAccess<'_>, receipts: [ReceiveId; N]) -> Source {
        let state = held
            .access(&self.position.storage.0)
            .expect("joint issuer Turn");
        assert!(self.check(state).is_ok());
        let batch = *state.state.pending().expect("preflighted offer");
        state.state.resolve(Delivered { batch, receipts });
        batch.source
    }
}

#[cfg(test)]
impl<Source, Permit, const N: usize> Group<Source, Permit, N> {
    pub(super) fn exhaust_generation_for_test(&self) -> Result<(), Error> {
        Ok(self
            .0
            .acquire(|state| state.generation = Some(Generation::LAST))?)
    }
}
