//! Grouped FirstIssue for trusted domain owners and resident kernel receivers.

use core::ptr;

use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{Error, LeafSlot};

/// Finite policy bound for one atomic group. The caller supplies the actual
/// Turn capacity for every receiver, issuer, and resource participant.
pub const MAX_RECEIVERS: usize = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IssueId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Terms<Source, Permit> {
    source: Source,
    permit: Permit,
}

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
pub struct FirstIssue<Source, Permit, const N: usize>(TurnLock<IssuerState<Source, Permit, N>>);

impl<Source, Permit, const N: usize> FirstIssue<Source, Permit, N> {
    pub const fn new() -> Self {
        Self(TurnLock::new(IssuerState {
            owned: false,
            generation: None,
            record: IssueRecord::Vacant,
        }))
    }

    pub fn claim(&'static self) -> Result<Issuer<Source, Permit, N>, Error> {
        self.0.acquire(|state| {
            if state.owned {
                return Err(Error::Installed);
            }
            state.owned = true;
            Ok(Issuer(self))
        })?
    }
}

impl<Source, Permit, const N: usize> Default for FirstIssue<Source, Permit, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// A unique issuing owner, never recovered from an offer or its receipt.
pub struct Issuer<Source: 'static, Permit: 'static, const N: usize>(
    &'static FirstIssue<Source, Permit, N>,
);

/// An offer identifies one fixed source and ordered list of typed permits.
/// Observing these terms confers no root holding and cannot publish them.
#[derive(Clone, Copy)]
pub struct Offer<Source: 'static, Permit: 'static, const N: usize> {
    position: &'static FirstIssue<Source, Permit, N>,
    id: IssueId,
}

impl<Source: Copy + Eq, Permit: Copy + Eq, const N: usize> Issuer<Source, Permit, N> {
    /// Resume the original offer or terminal decision from resident state.
    pub fn resume(&self) -> Result<Option<Offer<Source, Permit, N>>, Error> {
        Ok(self.0.0.acquire(|state| {
            (!matches!(state.record, IssueRecord::Vacant))
                .then(|| self.offer_at(state.generation.expect("original issue generation")))
        })?)
    }

    fn offer_at(&self, generation: Generation) -> Offer<Source, Permit, N> {
        Offer {
            position: self.0,
            id: IssueId {
                slot: ptr::from_ref(self.0).addr(),
                generation,
            },
        }
    }

    pub(in crate::basis) fn offer(
        &self,
        source: Source,
        permits: [Permit; N],
    ) -> Result<Offer<Source, Permit, N>, Error> {
        if N == 0 || N > MAX_RECEIVERS {
            return Err(Error::Exhausted);
        }
        self.0.0.acquire(|state| {
            let generation = match &state.record {
                IssueRecord::Vacant => {
                    let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
                    state.generation = Some(generation);
                    state.record = IssueRecord::Offered { source, permits };
                    generation
                }
                IssueRecord::Offered {
                    source: original,
                    permits: terms,
                } if *original == source && *terms == permits => {
                    state.generation.expect("existing issue generation")
                }
                _ => return Err(Error::Installed),
            };
            Ok(self.offer_at(generation))
        })?
    }

    pub fn withdraw(&self, offer: Offer<Source, Permit, N>) -> Result<(), Error> {
        self.check_owner(offer)?;
        self.0.0.acquire(|state| {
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
        self.0.0.acquire(|state| {
            offer.check(state)?;
            if !matches!(state.record, IssueRecord::Published { receipts: actual, .. } if actual == receipts) {
                return Err(Error::Receiver);
            }
            state.record = IssueRecord::Vacant;
            Ok(())
        })?
    }

    fn check_owner(&self, offer: Offer<Source, Permit, N>) -> Result<(), Error> {
        if !ptr::eq(offer.position, self.0) {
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
        plan.insert(&self.0.0).map_err(|_| Error::Protection)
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
        let state = held.access(&self.0.0).ok_or(Error::Protection)?;
        offer.check(state)?;
        let IssueRecord::Published { receipts, .. } = &state.record else {
            return Err(Error::Receiver);
        };
        for (index, consent) in accepted.iter().enumerate() {
            if consent.issue != offer.id || consent.index != index || consent.id != receipts[index]
            {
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
        for (index, consent) in accepted.iter().enumerate() {
            if consent.issue != offer.id
                || consent.index != index
                || accepted[..index]
                    .iter()
                    .any(|other| ptr::eq(consent.position, other.position))
            {
                return Err(Error::Receiver);
            }
            plan.insert(&consent.position.0)
                .map_err(|_| Error::Protection)?;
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
        let state = held.access(&self.0.0).ok_or(Error::Protection)?;
        offer.check(state)?;
        if !matches!(state.record, IssueRecord::Offered { source: actual, permits: actual_permits } if actual == source && permits == actual_permits)
        {
            return Err(Error::Receiver);
        }
        let mut roots = [Generation::FIRST; N];
        for (index, consent) in accepted.iter().enumerate() {
            if consent.issue != offer.id
                || consent.index != index
                || accepted[..index]
                    .iter()
                    .any(|other| ptr::eq(consent.position, other.position))
            {
                return Err(Error::Receiver);
            }
            let position = held.access(&consent.position.0).ok_or(Error::Protection)?;
            consent.check(position)?;
            if !matches!(
                position.record,
                ReceiveRecord::Consenting(reserved)
                    if reserved == Reservation { issue: offer.id, index, terms: Terms { source, permit: permits[index] } }
            ) {
                return Err(Error::Receiver);
            }
            roots[index] = position.root.next_publication()?;
        }
        Ok(PreparedIssue {
            offer,
            source,
            permits,
            accepted,
            roots,
            held,
        })
    }
}

impl<Source: Copy, Permit: Copy, const N: usize> Offer<Source, Permit, N> {
    pub fn id(self) -> IssueId {
        self.id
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

/// Preflighted group for this joint Turn. Finish it in the domain's real
/// resource commit, with no intervening mutations to the checked owners.
pub(in crate::basis) struct PreparedIssue<
    'turn,
    'held,
    Source: 'static,
    Permit: 'static,
    const N: usize,
> {
    offer: Offer<Source, Permit, N>,
    source: Source,
    permits: [Permit; N],
    accepted: [Consent<Source, Permit>; N],
    roots: [Generation; N],
    held: &'turn mut TurnAccess<'held>,
}

impl<'held, Source: Copy + Eq, Permit: Copy + Eq, const N: usize>
    PreparedIssue<'_, 'held, Source, Permit, N>
{
    /// Commit the real owner's preflighted resource under this same Turn.
    /// The callback is the owner's infallible final write operation.
    pub(in crate::basis) fn publish(
        self,
        publish_resource: impl FnOnce(&mut TurnAccess<'held>, IssueId),
    ) -> [ReceiveId; N] {
        let held = self.held;
        let receipts = self.accepted.map(|accepted| accepted.id);
        for (index, accepted) in self.accepted.into_iter().enumerate() {
            let state = held
                .access(&accepted.position.0)
                .expect("joint receiver Turn");
            let expected = Reservation {
                issue: self.offer.id,
                index,
                terms: Terms {
                    source: self.source,
                    permit: self.permits[index],
                },
            };
            assert!(accepted.check(state).is_ok());
            assert!(
                matches!(state.record, ReceiveRecord::Consenting(reserved) if reserved == expected)
            );
            let root = self.roots[index];
            state.root.publish(root, expected.terms.permit);
            state.record = ReceiveRecord::Published {
                issue: expected.issue,
                index: expected.index,
                source: expected.terms.source,
                root,
            };
        }
        let state = held
            .access(&self.offer.position.0)
            .expect("joint issuer Turn");
        assert!(self.offer.check(state).is_ok());
        assert!(
            matches!(state.record, IssueRecord::Offered { source, permits } if source == self.source && permits == self.permits)
        );
        state.record = IssueRecord::Published {
            source: self.source,
            permits: self.permits,
            receipts,
        };
        publish_resource(held, self.offer.id);
        receipts
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Reservation<Source, Permit> {
    issue: IssueId,
    index: usize,
    terms: Terms<Source, Permit>,
}

enum ReceiveRecord<Source, Permit> {
    Vacant,
    Consenting(Reservation<Source, Permit>),
    Published {
        issue: IssueId,
        index: usize,
        source: Source,
        root: Generation,
    },
}

struct ReceiverState<Source, Permit> {
    owned: bool,
    generation: Option<Generation>,
    record: ReceiveRecord<Source, Permit>,
    root: LeafSlot<Permit>,
    // Optional independent exit retained by this exact founding role.
    continuous: Option<super::UseTarget>,
}

/// The actual recipient's prepaid stable receive and holding position.
/// Different positions produce independently revocable sibling roots.
pub struct FirstReceiver<Source, Permit>(TurnLock<ReceiverState<Source, Permit>>);

impl<Source, Permit> FirstReceiver<Source, Permit> {
    pub const fn new() -> Self {
        Self(TurnLock::new(ReceiverState {
            owned: false,
            generation: None,
            record: ReceiveRecord::Vacant,
            root: LeafSlot::EMPTY,
            continuous: None,
        }))
    }

    pub fn claim(&'static self) -> Result<Receiver<Source, Permit>, Error> {
        self.0.acquire(|state| {
            if state.owned {
                return Err(Error::Installed);
            }
            state.owned = true;
            Ok(Receiver(self))
        })?
    }

    /// Check the actual resident owner's appointed position independently
    /// of the issuer's otherwise valid group consent.
    pub(crate) fn matches_consent(&self, consent: &Consent<Source, Permit>) -> bool {
        ptr::eq(self, consent.position)
    }

    /// A domain's own embedded recipient may retain its genuine published
    /// holding with its resource record in the original publication Turn.
    pub(crate) fn installed(
        &'static self,
        held: &mut TurnAccess<'_>,
        consent: Consent<Source, Permit>,
    ) -> Result<Holding<Source, Permit>, Error>
    where
        Permit: Copy,
    {
        if !self.matches_consent(&consent) {
            return Err(Error::Receiver);
        }
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        consent.check(state)?;
        match state.record {
            ReceiveRecord::Published { issue, root, .. }
                if issue == consent.issue && state.root.get(root)?.is_held() =>
            {
                Ok(Holding {
                    position: self,
                    id: consent.id,
                    issued_by: issue,
                })
            }
            _ => Err(Error::Receiver),
        }
    }
}

impl<Source, Permit> Default for FirstReceiver<Source, Permit> {
    fn default() -> Self {
        Self::new()
    }
}

/// Unique actual recipient; it can consent or read only in its own receiver.
pub struct Receiver<Source: 'static, Permit: 'static>(&'static FirstReceiver<Source, Permit>);

/// Non-authorizing exact target consent. Only the participant's Receiver
/// or the domain's joint publication can settle it.
#[derive(Clone, Copy)]
pub struct Consent<Source: 'static, Permit: 'static> {
    position: &'static FirstReceiver<Source, Permit>,
    id: ReceiveId,
    issue: IssueId,
    index: usize,
}

impl<Source, Permit> Consent<Source, Permit> {
    pub fn id(&self) -> ReceiveId {
        self.id
    }

    fn check(&self, state: &ReceiverState<Source, Permit>) -> Result<(), Error> {
        if state.generation != Some(self.id.generation)
            || matches!(state.record, ReceiveRecord::Vacant)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

impl<Source: Copy + Eq, Permit: Copy + Eq> Receiver<Source, Permit> {
    /// Explicitly consent to the original issue, role, source and permission
    /// as a real owner separate from the issuer. Replaying exact consent
    /// before publication returns the original slot generation.
    pub fn consent<const N: usize>(
        &self,
        offer: Offer<Source, Permit, N>,
        index: usize,
        source: Source,
        permit: Permit,
        mode: TurnMode,
    ) -> Result<Consent<Source, Permit>, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&offer.position.0).expect("original offer Turn");
        plan.insert(&self.0.0).expect("original receiver Turn");
        plan.acquire(mode, |held| {
            let offer_state = held.access(&offer.position.0).expect("original offer Turn");
            if !matches!(offer_state.record, IssueRecord::Offered { .. })
                || offer.terms_locked(offer_state, index)? != (source, permit)
            {
                return Err(Error::Receiver);
            }
            let position = held.access(&self.0.0).expect("original receiver Turn");
            let original = Reservation {
                issue: offer.id,
                index,
                terms: Terms { source, permit },
            };
            let generation = match position.record {
                ReceiveRecord::Vacant => {
                    let generation =
                        Generation::next(position.generation).ok_or(Error::Exhausted)?;
                    position.generation = Some(generation);
                    position.record = ReceiveRecord::Consenting(original);
                    generation
                }
                ReceiveRecord::Consenting(existing) if existing == original => {
                    position.generation.expect("original consent generation")
                }
                _ => return Err(Error::Installed),
            };
            Ok(self.consent_at(generation, original.issue, original.index))
        })?
    }

    fn consent_at(
        &self,
        generation: Generation,
        issue: IssueId,
        index: usize,
    ) -> Consent<Source, Permit> {
        Consent {
            position: self.0,
            id: ReceiveId {
                slot: ptr::from_ref(self.0).addr(),
                generation,
            },
            issue,
            index,
        }
    }

    /// Recover the legitimate recipient's original consent or delivered
    /// identity after the immediate caller has lost the returned value.
    pub fn resume(&self) -> Result<Option<Consent<Source, Permit>>, Error> {
        Ok(self.0.0.acquire(|state| {
            let (issue, index) = match state.record {
                ReceiveRecord::Consenting(original) => (original.issue, original.index),
                ReceiveRecord::Published { issue, index, .. } => (issue, index),
                ReceiveRecord::Vacant => return None,
            };
            let generation = state.generation.expect("original receive generation");
            Some(self.consent_at(generation, issue, index))
        })?)
    }

    /// Target withdrawal is ordered against the same jointly published
    /// offer. It cannot withdraw an already published holding.
    pub fn withdraw(&self, consent: Consent<Source, Permit>) -> Result<(), Error> {
        if !ptr::eq(consent.position, self.0) {
            return Err(Error::Receiver);
        }
        self.0.0.acquire(|state| {
            consent.check(state)?;
            match state.record {
                ReceiveRecord::Consenting(reserved)
                    if reserved.issue == consent.issue && reserved.index == consent.index =>
                {
                    state.record = ReceiveRecord::Vacant;
                    Ok(())
                }
                _ => Err(Error::Receiver),
            }
        })?
    }

    /// Read only the genuine installed holding and its independent revoker.
    /// A released holder remains released even when its receipt is replayed.
    pub fn read(
        &self,
        id: ReceiveId,
    ) -> Result<Option<(Holding<Source, Permit>, Revoker<Source, Permit>)>, Error> {
        self.0.0.acquire(|state| {
            self.check(id, state)?;
            match state.record {
                ReceiveRecord::Published { issue, root, .. } => {
                    if !state.root.get(root)?.is_held() {
                        return Ok(None);
                    }
                    let holding = Holding {
                        position: self.0,
                        id,
                        issued_by: issue,
                    };
                    Ok(Some((holding, Revoker(holding))))
                }
                _ => Err(Error::Receiver),
            }
        })?
    }

    pub fn acknowledge(&self, id: ReceiveId) -> Result<(), Error> {
        self.0.0.acquire(|state| {
            self.check(id, state)?;
            match state.record {
                ReceiveRecord::Published { root, .. } => {
                    if state.continuous.is_some() {
                        return Err(Error::References);
                    }
                    state.root.reclaim(root)?;
                    state.record = ReceiveRecord::Vacant;
                    Ok(())
                }
                _ => Err(Error::Receiver),
            }
        })?
    }

    fn check(&self, id: ReceiveId, state: &ReceiverState<Source, Permit>) -> Result<(), Error> {
        if id.slot != ptr::from_ref(self.0).addr()
            || state.generation != Some(id.generation)
            || matches!(state.record, ReceiveRecord::Vacant)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Holding<Source: 'static, Permit: 'static> {
    position: &'static FirstReceiver<Source, Permit>,
    id: ReceiveId,
    issued_by: IssueId,
}

/// Observation of an exact installed receive position. A reference may
/// be passed to a prospective counterparty without handing it permission
/// to act, revoke or consume the recipient's actual holding.
#[derive(Clone, Copy)]
pub struct Reference<Source: 'static, Permit: 'static> {
    position: &'static FirstReceiver<Source, Permit>,
    id: ReceiveId,
    issued_by: IssueId,
}

impl<Source, Permit> Reference<Source, Permit> {
    pub(in crate::basis) fn identity(self) -> (ReceiveId, IssueId) {
        (self.id, self.issued_by)
    }
}

impl<Source, Permit> PartialEq for Reference<Source, Permit> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.position, other.position)
            && self.id == other.id
            && self.issued_by == other.issued_by
    }
}

impl<Source, Permit> Eq for Reference<Source, Permit> {}

impl<Source: Copy + Eq, Permit: Copy> Reference<Source, Permit> {
    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.position.0).map_err(|_| Error::Protection)
    }

    /// Verify liveness against the actual retained source and founding
    /// issue. This observation never returns an acting permit.
    pub fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<(), Error> {
        self.live(held, issue, source).map(|_| ())
    }

    /// Observe that the current holder also has the exact expected terms.
    pub fn validate_permit(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
        expected: Permit,
    ) -> Result<(), Error>
    where
        Permit: Eq,
    {
        if self.live(held, issue, source)? != expected {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn live(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        if state.generation != Some(self.id.generation) || issue != self.issued_by {
            return Err(Error::Receiver);
        }
        match state.record {
            ReceiveRecord::Published {
                issue: original,
                source: original_source,
                root,
                ..
            } if original == issue && original_source == source => state.root.get(root)?.resolve(),
            _ => Err(Error::Receiver),
        }
    }
}

impl<Source: Copy + Eq, Permit: Copy> Holding<Source, Permit> {
    pub fn id(&self) -> ReceiveId {
        self.id
    }

    pub fn reference(&self) -> Reference<Source, Permit> {
        Reference {
            position: self.position,
            id: self.id,
            issued_by: self.issued_by,
        }
    }

    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.position.0).map_err(|_| Error::Protection)
    }

    /// The actual consuming domain must use its own retained founding
    /// IssueId. A distinct issuer over the same value grants no access.
    pub fn resolve(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        let (original_source, root) = self.original(state)?;
        if self.issued_by != issue || original_source != source {
            return Err(Error::Receiver);
        }
        state.root.get(root)?.resolve()
    }

    fn original(
        &self,
        state: &ReceiverState<Source, Permit>,
    ) -> Result<(Source, Generation), Error> {
        if state.generation != Some(self.id.generation) {
            return Err(Error::Receiver);
        }
        match state.record {
            ReceiveRecord::Published {
                issue,
                source,
                root,
                ..
            } if issue == self.issued_by => Ok((source, root)),
            _ => Err(Error::Receiver),
        }
    }

    /// The enclosing joint operation must first validate the live permit to
    /// install a use. Retirement can reach this original position after revoke.
    pub(in crate::basis) fn continuous<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut Option<super::UseTarget>, Error> {
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        self.original(state)?;
        Ok(&mut state.continuous)
    }

    /// Consumes the original external holding even after independent revoke.
    pub fn release(self) -> Result<(), Error> {
        self.position.0.acquire(|state| {
            let (_, root) = self.original(state)?;
            state.root.get_mut(root)?.consume()?;
            Ok(())
        })?
    }

    /// A resident domain can jointly record the last use of an installed
    /// role, consume its holding, and acknowledge its exact local receipt.
    pub(crate) fn release_and_acknowledge_locked(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        let (_, root) = self.original(state)?;
        if state.continuous.is_some() {
            return Err(Error::References);
        }
        state.root.get_mut(root)?.consume()?;
        state
            .root
            .reclaim(root)
            .expect("just exhausted original root");
        state.record = ReceiveRecord::Vacant;
        Ok(())
    }
}

/// Revocation affects only its own original sibling root and generation.
pub struct Revoker<Source: 'static, Permit: 'static>(Holding<Source, Permit>);

impl<Source: Copy + Eq, Permit: Copy> Revoker<Source, Permit> {
    pub fn revoke(&self) -> Result<(), Error> {
        self.0.position.0.acquire(|state| {
            let (_, root) = self.0.original(state)?;
            state.root.get_mut(root)?.shut();
            Ok(())
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/first_issue.rs"]
mod tests;
