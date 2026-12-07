//! Exact offers, independent consent positions and grouped receipt settlement.

use core::{any::TypeId, ptr};

use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use crate::basis::pend::{
    Error, Founding, HeldPend, HoldingAccess, HoldingOwner, HoldingPosition, PendPool, PositionRef,
    PositionSeal, PreparedUse, RootReceipt, RootRef, Sweep, UseTarget,
};

/// Finite policy bound for one atomic group. The caller supplies the actual
/// Turn capacity for every receiver, issuer, and resource participant.
pub const MAX_RECEIVERS: usize = 10;

pub(in crate::basis) struct ReceiveSeal(());

/// One founding receipt joins its receiving position, original Node, Origin,
/// and the edge supply used by registered effects. A root has no ancestors.
pub(crate) const RECEIPT_TURNS: usize = 4;
pub(crate) const RECEIPT_PINS: usize = 1;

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
            Ok(Issuer(self, supply))
        })?
    }
}

impl<Source, Permit, const N: usize> Default for OfferSlot<Source, Permit, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// A unique issuing owner, never recovered from an offer or its receipt.
pub struct Issuer<Source: 'static, Permit: 'static, const N: usize>(
    &'static OfferSlot<Source, Permit, N>,
    &'static PendPool<Permit>,
);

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
        self.0.0.acquire(|state| {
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
        plan.insert(&self.0.0).map_err(|_| Error::Protection)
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
            held.access(&self.0.0).ok_or(Error::Protection)?,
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

    pub(in crate::basis) fn check_owner(
        &self,
        offer: Offer<Source, Permit, N>,
    ) -> Result<(), Error> {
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
        self.1.plan_publication(plan);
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

        for (index, consent) in accepted.iter().enumerate() {
            if consent.issue != offer.id
                || consent.index != index
                || accepted[..index]
                    .iter()
                    .any(|other| ptr::eq(consent.position, other.position))
            {
                return Err(Error::Receiver);
            }
            let position = consent.position.protected(held)?;
            consent.check(position)?;
            if !matches!(
                position.record,
                ReceiveRecord::Consenting(reserved)
                    if reserved == Reservation { issue: offer.id, index, terms: Terms { source, permit: permits[index] } }
            ) {
                return Err(Error::Receiver);
            }
            position.position.next_generation()?;
        }
        self.1.check_publications(held, N)?;
        Ok(PreparedIssue {
            supply: self.1,
            offer,
            source,
            permits,
            accepted,
            held,
        })
    }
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
            let destination = PositionRef::new(accepted.position, None, 0)
                .prepare(self.held)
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
        let receipts = self.accepted.map(|accepted| accepted.id);
        for (index, receipt) in roots.into_iter().enumerate() {
            let state = self.accepted[index]
                .position
                .protected(held)
                .expect("joint receiver Turn");
            state.record = ReceiveRecord::Published {
                issue: self.offer.id,
                index,
                source: self.source,
                root: receipt,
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
        (
            receipts,
            publish_resource(held, self.offer.id, roots.map(|root| root.holding())),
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
        let destination =
            PositionRef::new(self.accepted[0].position, None, 0).prepare(self.held)?;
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

#[derive(Clone, Copy, Eq, PartialEq)]
struct Reservation<Source, Permit> {
    issue: IssueId,
    index: usize,
    terms: Terms<Source, Permit>,
}

enum ReceiveRecord<Source, Permit: 'static> {
    Vacant,
    Consenting(Reservation<Source, Permit>),
    Published {
        issue: IssueId,
        index: usize,
        source: Source,
        root: RootReceipt<Permit>,
    },
}

struct ReceiverState<Source, Permit: 'static> {
    owned: bool,
    generation: Option<Generation>,
    record: ReceiveRecord<Source, Permit>,
    position: HoldingPosition,
}

/// The actual recipient's prepaid stable receive and holding position.
/// Different positions produce independently revocable sibling roots.
pub struct ConsentSlot<Source: 'static, Permit: 'static>(TurnLock<ReceiverState<Source, Permit>>);

impl<Source: Send + 'static, Permit: Copy + Send + Sync> HoldingOwner
    for ConsentSlot<Source, Permit>
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.0);
    }

    fn accepts_permit(&self, permit: TypeId) -> bool {
        permit == TypeId::of::<Permit>()
    }

    fn check_distribution(
        &'static self,
        _held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<(), Error> {
        if epoch.is_some() {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn inspect<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a HoldingPosition, Error> {
        if epoch.is_some() || index != 0 {
            return Err(Error::Receiver);
        }
        Ok(&self.protected(held)?.position)
    }

    fn withdraw(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        _seal: PositionSeal,
    ) -> Result<HeldPend, Error> {
        if epoch.is_some() || index != 0 {
            return Err(Error::Receiver);
        }
        self.protected(held)?.position.withdraw(generation)
    }

    fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        holding: HeldPend,
        _seal: PositionSeal,
    ) {
        assert!(epoch.is_none() && index == 0);
        assert!(holding.has_permit::<Permit>());
        self.protected(held)
            .expect("joint receiver Turn")
            .position
            .accept(generation, holding);
    }
}

impl<Source: Send + 'static, Permit: Copy + Send + Sync> ConsentSlot<Source, Permit> {
    fn protected<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut ReceiverState<Source, Permit>, Error> {
        held.access(&self.0).ok_or(Error::Protection)
    }

    fn acquire<R>(
        &self,
        f: impl FnOnce(&mut ReceiverState<Source, Permit>) -> R,
    ) -> Result<R, Error> {
        Ok(self.0.acquire(f)?)
    }

    fn plan_receipt(
        &'static self,
        id: ReceiveId,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        plan.insert(&self.0).map_err(|_| Error::Protection)?;
        let root = self.acquire(|state| {
            if state.generation != Some(id.generation) {
                return None;
            }
            match state.record {
                ReceiveRecord::Published { root, .. } => Some(root),
                _ => None,
            }
        })?;
        if let Some(root) = root {
            root.holding().plan(plan)?;
        }
        Ok(())
    }

    pub const fn new() -> Self {
        Self(TurnLock::new(ReceiverState {
            owned: false,
            generation: None,
            record: ReceiveRecord::Vacant,
            position: HoldingPosition::EMPTY,
        }))
    }

    pub fn claim(&'static self) -> Result<Receiver<Source, Permit>, Error> {
        self.acquire(|state| {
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
        let state = self.protected(held)?;
        consent.check(state)?;
        match state.record {
            ReceiveRecord::Published { issue, .. }
                if issue == consent.issue && !state.position.is_vacant() =>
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

impl<Source: Send + 'static, Permit: Copy + Send + Sync> Default for ConsentSlot<Source, Permit> {
    fn default() -> Self {
        Self::new()
    }
}

/// Unique actual recipient; it can consent or read only in its own receiver.
pub struct Receiver<Source: 'static, Permit: 'static>(&'static ConsentSlot<Source, Permit>);

/// Non-authorizing exact target consent. Only the participant's Receiver
/// or the domain's joint publication can settle it.
#[derive(Clone, Copy)]
pub struct Consent<Source: 'static, Permit: 'static> {
    position: &'static ConsentSlot<Source, Permit>,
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

impl<Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync> Receiver<Source, Permit> {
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
            let position = self.0.protected(held).expect("original receiver Turn");
            let original = Reservation {
                issue: offer.id,
                index,
                terms: Terms { source, permit },
            };
            let generation = match position.record {
                ReceiveRecord::Vacant => {
                    let generation = Generation::next(position.generation)
                        .ok_or(Error::IdentityExhausted)?;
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
        Ok(self.0.acquire(|state| {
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
        self.0.acquire(|state| {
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
        self.0.acquire(|state| {
            self.check(id, state)?;
            match state.record {
                ReceiveRecord::Published { issue, .. } => {
                    if state.position.is_vacant() {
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

    /// Forget the exact delivered receipt after its installed holding and
    /// domain relationships have settled. The typed Pool owns physical return.
    pub fn acknowledge(&self, id: ReceiveId) -> Result<(), Error> {
        let root = self.0.acquire(|state| {
            self.check(id, state)?;
            match state.record {
                ReceiveRecord::Published { root, .. } => Ok(root),
                _ => Err(Error::Receiver),
            }
        })??;
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        // A detached or returned root cannot be republished at its old
        // identity. Its receipt can still be acknowledged after reclamation.
        let already_settled = match root.plan_retirement(&mut plan) {
            Ok(()) => false,
            Err(Error::Receiver) => true,
            Err(error) => return Err(error),
        };
        plan.acquire(TurnMode::Fast, |held| {
            let state = self.0.protected(held)?;
            self.check(id, state)?;
            if !matches!(state.record, ReceiveRecord::Published { root: original, .. } if original == root)
            {
                return Err(Error::Receiver);
            }
            let vacant = state.position.is_vacant();
            // Preserve the receipt contract: unsettled domain relationships
            // take precedence over a still installed receiving holding.
            if !already_settled {
                root.check_relationships(held)?;
            }
            if !vacant {
                return Err(Error::Receiver);
            }
            if !already_settled {
                root.detach_empty(held)?;
            }
            self.0.protected(held)?.record = ReceiveRecord::Vacant;
            Ok(())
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
    position: &'static ConsentSlot<Source, Permit>,
    id: ReceiveId,
    issued_by: IssueId,
}

/// Observation of an exact installed receive position. A reference may
/// be passed to a prospective counterparty without handing it permission
/// to act, revoke or consume the recipient's actual holding.
#[derive(Clone, Copy)]
pub struct Reference<Source: 'static, Permit: 'static> {
    position: &'static ConsentSlot<Source, Permit>,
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

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Reference<Source, Permit> {
    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.position.plan_receipt(self.id, plan)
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
        let state = self.position.protected(held)?;
        if state.generation != Some(self.id.generation) || issue != self.issued_by {
            return Err(Error::Receiver);
        }
        match state.record {
            ReceiveRecord::Published {
                issue: original,
                source: original_source,
                root,
                ..
            } if original == issue && original_source == source => root.holding().resolve(held),
            _ => Err(Error::Receiver),
        }
    }
}

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Holding<Source, Permit> {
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
        self.position.plan_receipt(self.id, plan)
    }

    /// The actual consuming domain must use its own retained founding
    /// IssueId. A distinct issuer over the same value grants no access.
    pub fn resolve(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        let state = self.position.protected(held)?;
        let (original_source, root) = self.original(state)?;
        if self.issued_by != issue || original_source != source {
            return Err(Error::Receiver);
        }
        root.holding().resolve(held)
    }

    fn original(
        &self,
        state: &ReceiverState<Source, Permit>,
    ) -> Result<(Source, RootReceipt<Permit>), Error> {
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

    pub(in crate::basis) fn prepare_use(
        &self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, Error> {
        let (_, root) = self.original(self.position.protected(held)?)?;
        root.holding().prepare_use(held, target)
    }

    /// Consumes the original external holding even after independent revoke.
    pub fn release(self) -> Result<(), Error> {
        let (_, root) = self.position.acquire(|state| self.original(state))??;
        root.holding().release()
    }

    /// Include the original receiver and all participants of its last-root
    /// settlement, including the actual Pool for a supplied root.
    pub(crate) fn plan_retirement(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.position.plan(plan);
        // A completed concurrent retirement may already have consumed this
        // receipt. Its domain's joint record is rechecked at commitment.
        let root = self
            .position
            .acquire(|state| self.original(state).ok().map(|(_, root)| root))?;
        if let Some(root) = root {
            root.plan_retirement(plan)?;
        }
        Ok(())
    }

    /// A domain can jointly record the last use of an installed role,
    /// consume its holding, and acknowledge its exact local receipt.
    pub(crate) fn release_and_acknowledge_locked(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let state = self.position.protected(held)?;
        let (_, root) = self.original(state)?;
        root.release_last(held)?;
        self.position.protected(held)?.record = ReceiveRecord::Vacant;
        Ok(())
    }
}

/// Revocation affects only its own original sibling root and generation.
pub struct Revoker<Source: 'static, Permit: 'static>(Holding<Source, Permit>);

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Revoker<Source, Permit> {
    pub fn revoke(&self) -> Result<(), Error> {
        self.begin_revoke().map(|_| ())
    }

    /// Return the exact sweep so registered resource owners can accept their exits.
    pub fn begin_revoke(&self) -> Result<Sweep, Error> {
        let (_, root) = self.0.position.acquire(|state| self.0.original(state))??;
        root.revoker().revoke()
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/cage/consent.rs"]
mod tests;
