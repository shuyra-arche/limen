//! Prepaid requests and exact attempts. A publication result has its own
//! lifetime, independent of the Memo, native leaf and source reservation.
use crate::{
    basis::{
        hold::{HeldAt, Publication, RecoveryWindow, data::LocalPublication},
        mapping::{
            DeckId, DeckPermit, Error, MemoId, NestId, NestStorage, SpanId, ViewId,
            view::ViewPositions,
        },
        material::{Rights, grip},
        pend::{self, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration, UseTarget},
    },
    utils::{
        identity::treaty::{
            Generation, Key, Slot, TableStorage, Use, release_reader, retain_reader,
        },
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use limen_treaty::model::NestAddress;

pub type RecoveryRequestId = super::super::identity::EntryId<Request>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryAttempt {
    pub request: RecoveryRequestId,
    generation: Generation,
}

impl RecoveryAttempt {
    pub(super) fn nest(self) -> NestId {
        self.request.nest()
    }

    // An observation follows the original request after the Nest itself
    // retires. Its key already names the permanent owner and generation.
    pub(crate) fn plan_observation(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.nest().storage().state)
            .expect("original Nest");
    }

    fn pager<'a>(self, held: &'a mut TurnAccess<'_>) -> &'a mut super::Pager {
        &mut held
            .access(&self.nest().storage().state)
            .expect("original Nest")
            .pager
    }

    pub(crate) fn observe(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(DeckId, RecoveryDecision), Error> {
        let request = self.pager(held).request(self)?;
        Ok((request.deck, request.decision()))
    }

    pub(crate) fn retain_observation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let request = self.pager(held).request_mut(self)?;
        retain_reader(&mut request.readers).ok_or(Error::Capacity)
    }

    pub(crate) fn release_observation(self, held: &mut TurnAccess<'_>) {
        // Retry replaces an attempt without recycling its request position.
        let request = self
            .pager(held)
            .original_request_mut(self.request)
            .expect("retained recovery request");
        release_reader(&mut request.readers);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryAddress {
    pub deck: DeckId,
    pub span: SpanId,
    pub address: NestAddress,
    pub access: Rights,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryInput {
    pub held: HeldAt,
    pub publication: Publication,
    pub access: grip::Id,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryDecision {
    Waiting,
    Cancelled,
    Published {
        input: RecoveryInput,
        view: ViewId,
        revision: u64,
    },
}

// The original Slot supplies the publication scope. The independent
// access still names its Cell after both the View and the Slot leave.
type PublicationResult = Result<(HeldAt, LocalPublication, grip::Id, ViewPositions, u64), ()>;

/// The request position supplies its slot and generation. Its Deck fixes
/// the original Nest even when that generation has retired. Only the
/// independent attempt number changes on retry.
pub struct Request {
    attempt: Generation,
    deck: DeckId,
    span: Key<()>,
    address: NestAddress,
    access: Rights,
    delivered: bool,
    readers: usize,
    // While the grant is retained, a decision can still be pending or
    // already visible to readers. Only a terminal history may outlive
    // the grant. Revocation closes admission before physical surrender.
    registration: Use<(RegisteredUse, Option<PublicationResult>), PublicationResult>,
}

impl Request {
    pub(super) fn terms(&self) -> RecoveryAddress {
        RecoveryAddress {
            deck: self.deck,
            span: SpanId::at(self.deck.nest(), self.span),
            address: self.address,
            access: self.access,
        }
    }

    // Preserve the recorded revision. Publication can reuse a View that
    // is already past revision one and Protect can change it again.
    pub(super) fn decision(&self) -> RecoveryDecision {
        let result = match &self.registration {
            Use::Pending((_, result)) => *result,
            Use::Ready(result) => Some(*result),
        };
        match result {
            None => RecoveryDecision::Waiting,
            Some(Err(())) => RecoveryDecision::Cancelled,
            Some(Ok((held, publication, access, view, revision))) => RecoveryDecision::Published {
                input: RecoveryInput {
                    held,
                    publication: Publication::at(held.flat(), publication),
                    access,
                },
                view: ViewId::at(self.deck, view),
                revision,
            },
        }
    }

    // Preserve a published result even when revocation initiated settlement.
    fn surrender_grant(&mut self) -> RegisteredUse {
        let Use::Pending((owner, result)) =
            core::mem::replace(&mut self.registration, Use::Ready(Err(())))
        else {
            unreachable!("checked original registration")
        };
        if let Some(result) = result {
            self.registration = Use::Ready(result);
        }
        owner
    }

    fn cancel_pending(&mut self) {
        if let Use::Pending((_, result)) = &mut self.registration {
            result.get_or_insert(Err(()));
        }
    }

    pub(super) fn grant_locator(&self) -> Option<Registration> {
        match &self.registration {
            Use::Pending((grant, _)) => Some(grant.locator()),
            Use::Ready(_) => None,
        }
    }

    fn at(&self, request: RecoveryRequestId) -> RecoveryAttempt {
        RecoveryAttempt {
            request,
            generation: self.attempt,
        }
    }
}

/// N request positions and an independent limit of N recovered Memos.
/// Acknowledgement can recycle a request while its Memo is still live.
pub type RecoveryRequests<const N: usize> = TableStorage<Request, N>;

impl super::Pager {
    fn next_request(&self, nest: NestId) -> Result<RecoveryRequestId, Error> {
        // Request discovery reports an exhausted supply as capacity.
        RecoveryRequestId::next(nest, &self.requests).map_err(|_| Error::Capacity)
    }

    fn request_at(&self, index: usize) -> Option<(RecoveryAttempt, &Request)> {
        let (position, request) = self.requests.published_at(index)?;
        let id = RecoveryRequestId::at(request.deck.nest(), position);
        Some((request.at(id), request))
    }

    fn original_request(&self, id: RecoveryRequestId) -> Option<&Request> {
        self.requests
            .get(id.local())
            .filter(|r| r.deck.nest() == id.nest())
    }

    pub(super) fn request(&self, attempt: RecoveryAttempt) -> Result<&Request, Error> {
        self.original_request(attempt.request)
            .filter(|r| r.attempt == attempt.generation)
            .ok_or(Error::Gone)
    }

    /// Discovery never copies the retained use or the observation count.
    pub(super) fn request_snapshot(
        &self,
        attempt: RecoveryAttempt,
    ) -> Result<(RecoveryAddress, RecoveryDecision, Option<Registration>), Error> {
        let r = self.request(attempt)?;
        Ok((r.terms(), r.decision(), r.grant_locator()))
    }

    pub(in crate::basis::mapping) fn waiting_on(&self, span: SpanId) -> Option<RecoveryAttempt> {
        (0..self.requests.capacity())
            .filter_map(|i| self.request_at(i))
            .find(|(_, r)| r.terms().span == span && matches!(r.registration, Use::Pending(_)))
            .map(|(attempt, _)| attempt)
    }

    fn original_request_mut(&mut self, id: RecoveryRequestId) -> Option<&mut Request> {
        self.requests
            .get_mut(id.local())
            .filter(|r| r.deck.nest() == id.nest())
    }

    fn request_mut(&mut self, attempt: RecoveryAttempt) -> Result<&mut Request, Error> {
        self.original_request_mut(attempt.request)
            .filter(|r| r.attempt == attempt.generation)
            .ok_or(Error::Gone)
    }
}

impl super::super::State {
    /// Called at the original joint publication after all admission and
    /// capacity checks. The history survives removal of the original View.
    pub(super) fn publish_recovery_result(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        view: ViewId,
        revision: u64,
    ) {
        let request = self.pager.request_mut(attempt).expect("original attempt");
        let Use::Pending((_, result @ None)) = &mut request.registration else {
            unreachable!("admitted waiting request")
        };
        *result = Some(Ok((
            input.held,
            input.publication.local(input.held.flat()),
            input.access,
            view.positions(request.deck),
            revision,
        )));
    }

    pub(crate) fn revoke_recovery(
        &mut self,
        nest: NestId,
        target: UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(id) = RecoveryRequestId::from_use(nest, target) else {
            return Ok(false);
        };
        let original = self.pager.original_request_mut(id).ok_or(Error::Scope)?;
        if original.grant_locator() != Some(grant) {
            return Err(Error::Scope);
        }
        original.cancel_pending();
        Ok(true)
    }
}

impl NestStorage {
    pub fn track_recovery_requests<const N: usize>(
        &mut self,
        storage: &'static mut RecoveryRequests<N>,
    ) -> Result<(), Error> {
        if N == 0 || Slot::new(N - 1).is_none() {
            return Err(Error::Capacity);
        }
        let state = self.state.get_mut();
        if state.entry.generation.is_some() || state.pager.requests.capacity() != 0 {
            return Err(Error::State);
        }
        state.pager.requests = storage.table(()).map_err(|_| Error::Capacity)?;
        Ok(())
    }

    /// Reserve a fresh original operation and a continuous recovery grant.
    /// Establishing a request does not grant any access to a Cell.
    pub fn request_recovery(
        &self,
        terms: RecoveryAddress,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        let admission = self.prepare_request(&terms, permit)?;
        let mut space = TurnWorkspace::<
            { 1 + RecoveryWindow::TURNS + HOLDING_TURNS + pend::CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; RecoveryWindow::PINS + 2 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        admission.plan_request(&mut plan)?;
        plan.acquire(mode, |held| admission.issue(held))?
    }

    pub(super) fn prepare_request<D: RequestOrigin<RecoveryAddress>>(
        &self,
        original: D,
        permit: HoldingAccess<DeckPermit>,
    ) -> Result<Admission<HoldingAccess<DeckPermit>, D>, Error> {
        let terms = original.key();
        if !matches!(terms.access, Rights::READ | Rights::WRITE | Rights::EXECUTE) {
            return Err(Error::Scope);
        }
        let (source, reservation) = self.state.acquire(|state| {
            Ok::<_, Error>((
                state.check_recovery_address(terms)?.source,
                state.span_authorization(terms.span)?.ok_or(Error::State)?,
            ))
        })??;
        Ok(Admission {
            original,
            source,
            reservation,
            grant: permit,
            route: (),
        })
    }

    /// Close any undecided trusted attempt in the same Turn as the Unit's End.
    /// The continuous grant remains discoverable until finish_end releases it.
    pub(crate) fn close_fault_attempt(
        &self,
        id: RecoveryRequestId,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    ) {
        let state = held.access(&self.state).expect("original Nest");
        if let Some(r) = state.pager.original_request_mut(id)
            && r.delivered
        {
            r.cancel_pending();
        }
    }

    pub(crate) fn cancel_original_request(&self, id: RecoveryRequestId) -> Result<(), Error> {
        let attempt = self
            .state
            .acquire(|s| s.pager.original_request(id).map(|r| r.at(id)))?;
        if let Some(attempt) = attempt {
            match self.cancel_recovery(attempt, TurnMode::Slow) {
                Ok(_) => (),
                Err(Error::Gone) => return Err(Error::Busy),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn recovery_decision(&self, attempt: RecoveryAttempt) -> Result<RecoveryDecision, Error> {
        self.state
            .acquire(|state| Ok(state.pager.request(attempt)?.decision()))?
    }

    /// An independent handler may replace only an undecided attempt.
    pub fn retry_recovery(
        &self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        let retry = self.prepare_retry(&attempt, |_| Ok(()))?;
        let mut space =
            TurnWorkspace::<{ 1 + RecoveryWindow::TURNS + 2 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; RecoveryWindow::PINS + 2 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        retry.plan_retry(&mut plan)?;
        plan.acquire(mode, |held| retry.replace(held))?
    }

    pub(super) fn prepare_retry<D: RequestOrigin<RecoveryAttempt>, R>(
        &self,
        original: D,
        route: impl FnOnce(&super::Bond) -> Result<R, Error>,
    ) -> Result<Admission<Registration, D, R>, Error> {
        self.state.acquire(|state| {
            let request = state.pager.request(original.key())?;
            let terms = request.terms();
            let bond = state.check_recovery_address(terms)?;
            let reservation = state.span_authorization(terms.span)?.ok_or(Error::State)?;
            let grant = request.grant_locator().ok_or(Error::Shut)?;
            // A delivered request needs the original fault descriptor.
            // Discover its route while the same Bond is still protected.
            let delivered = original.delivery();
            if request.delivered != delivered.is_some()
                || delivered.is_some_and(|expected| expected != terms)
            {
                return Err(Error::Scope);
            }
            Ok(Admission {
                source: bond.source,
                reservation,
                grant,
                original,
                route: route(bond)?,
            })
        })?
    }

    pub fn cancel_recovery(
        &self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
    ) -> Result<RecoveryDecision, Error> {
        self.settle_request(attempt, mode, None)
    }

    /// Withdraw the exact published Memo. The retained request still owns
    /// its result until acknowledgement, even if the Memo is already gone.
    pub fn retract_recovery(&self, attempt: RecoveryAttempt, memo: MemoId) -> Result<(), Error> {
        self.state.acquire(|state| {
            let request = state.pager.request(attempt)?;
            let RecoveryDecision::Published { view, .. } = request.decision() else {
                return Err(Error::Scope);
            };
            if view.memo() != memo {
                return Err(Error::Scope);
            }
            match state.close_memo(memo) {
                Err(Error::Gone) => Ok(()),
                result => result,
            }
        })?
    }

    pub fn acknowledge_recovery(
        &self,
        attempt: RecoveryAttempt,
        original: RecoveryDecision,
    ) -> Result<(), Error> {
        self.settle_request(attempt, TurnMode::Slow, Some(original))
            .map(|_| ())
    }

    /// Both exits surrender the exact registration under the request Turn.
    /// Only an acknowledgement of an unobserved terminal result returns
    /// the position. Cancellation preserves an existing publication.
    fn settle_request(
        &self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
        acknowledge: Option<RecoveryDecision>,
    ) -> Result<RecoveryDecision, Error> {
        let grant = self
            .state
            .acquire(|state| Ok::<_, Error>(state.pager.request(attempt)?.grant_locator()))??;
        let mut space = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("request");
        if let Some(g) = grant {
            g.plan_retirement(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            let recovery = &held.access(&self.state).expect("request").pager;
            let r = recovery.request(attempt)?;
            let decision = r.decision();
            if let Some(original) = acknowledge {
                if original == RecoveryDecision::Waiting
                    || decision != original
                    || r.grant_locator() != grant
                {
                    return Err(Error::State);
                }
                if r.readers != 0 {
                    return Err(Error::Busy);
                }
            } else if r.grant_locator() != grant {
                return Err(Error::Busy);
            }
            if let Some(g) = grant {
                g.check_retirement(held).map_err(Error::Pend)?;
                let request = held
                    .access(&self.state)
                    .expect("request")
                    .pager
                    .request_mut(attempt)
                    .expect("checked request");
                let owner = request.surrender_grant();
                owner.release(held);
            }
            let recovery = &mut held.access(&self.state).expect("request").pager;
            if acknowledge.is_some() {
                recovery
                    .requests
                    .remove_settled(attempt.request.local())
                    .expect("settled original request");
                Ok(decision)
            } else {
                let r = recovery.request_mut(attempt).expect("retained request");
                Ok(r.decision())
            }
        })?
    }
}

// Both planning and publication must use the same original input. Only
// the trusted fault path carries a notice obligation with that input.
pub(crate) trait RequestOrigin<Key> {
    fn key(&self) -> Key;
    fn delivery(&self) -> Option<RecoveryAddress> {
        None
    }
}

impl<Key: Copy> RequestOrigin<Key> for &Key {
    fn key(&self) -> Key {
        **self
    }
}

/// Discovery carries the two original source participants and exactly
/// one request grant. A fresh request joins a held permit. A replacement
/// must use the original registration. Only fault delivery needs to
/// retain a descriptor between discovery and joint publication.
pub(crate) struct Admission<Grant, Original, Route = ()> {
    source: RecoveryWindow,
    reservation: Registration,
    grant: Grant,
    pub(super) original: Original,
    pub(super) route: Route,
}

impl<D: RequestOrigin<RecoveryAddress>> Admission<HoldingAccess<DeckPermit>, D> {
    pub(super) fn plan_request(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(self.original.key().deck.state())
            .expect("original Nest");
        self.source.plan(plan).map_err(Error::Flat)?;
        self.reservation.plan_admission(plan).map_err(Error::Pend)?;
        self.grant.plan(plan).map_err(Error::Pend)
    }

    pub(super) fn issue(&self, held: &mut TurnAccess<'_>) -> Result<RecoveryAttempt, Error> {
        let terms = self.original.key();
        let Self {
            grant: permit,
            source,
            reservation,
            ..
        } = *self;
        let nest = terms.deck.owner();
        if !permit
            .resolve(held)
            .map_err(Error::Pend)?
            .admits_recovery(terms.deck)
        {
            return Err(Error::Scope);
        }
        source.validate(held).map_err(Error::Flat)?;
        source
            .check_bound(held, nest, terms.span)
            .map_err(Error::Flat)?;
        reservation.check_admission(held).map_err(Error::Pend)?;
        let state = held.access(&nest.state).expect("original Nest");
        state.check_recovery_address(terms)?;
        assert_eq!(terms.span.nest(), terms.deck.nest());
        let request = state.pager.next_request(terms.deck.nest())?;
        let prepared = permit
            .prepare_use(held, request.use_target())
            .map_err(Error::Pend)?;
        let grant = prepared.publish(held);
        let attempt = RecoveryAttempt {
            request,
            generation: Generation::FIRST,
        };
        let requests = &mut held
            .access(&nest.state)
            .expect("original Nest")
            .pager
            .requests;
        requests.publish_next(
            request.local(),
            Request {
                attempt: attempt.generation,
                deck: terms.deck,
                span: terms.span.local(),
                address: terms.address,
                access: terms.access,
                registration: Use::Pending((grant, None)),
                readers: 0,
                delivered: self.original.delivery().is_some(),
            },
        );
        Ok(attempt)
    }
}

impl<D: RequestOrigin<RecoveryAttempt>, R> Admission<Registration, D, R> {
    pub(super) fn plan_retry(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.original.key().plan_observation(plan);
        self.source.plan(plan).map_err(Error::Flat)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)?;
        self.reservation.plan_admission(plan).map_err(Error::Pend)
    }

    // An exact attempt fixes immutable terms and delivery mode.
    // Re-read the terms under the joint protection.
    pub(super) fn replace(&self, held: &mut TurnAccess<'_>) -> Result<RecoveryAttempt, Error> {
        let attempt = self.original.key();
        self.source.validate(held).map_err(Error::Flat)?;
        let nest = attempt.nest().storage();
        let terms = held
            .access(&nest.state)
            .expect("original Nest")
            .pager
            .request(attempt)?
            .terms();
        self.source
            .check_bound(held, nest, terms.span)
            .map_err(Error::Flat)?;
        self.grant.check_admission(held).map_err(Error::Pend)?;
        self.reservation
            .check_admission(held)
            .map_err(Error::Pend)?;
        let state = held.access(&nest.state).expect("original Nest");
        state.check_recovery_address(terms)?;
        let r = state.pager.request_mut(attempt)?;
        if r.delivered != self.original.delivery().is_some() {
            return Err(Error::Scope);
        }
        if !matches!(&r.registration, Use::Pending((grant, None)) if grant.locator() == self.grant)
        {
            return Err(Error::State);
        }
        r.attempt = Generation::next(Some(r.attempt)).ok_or(Error::Exhausted)?;
        Ok(r.at(attempt.request))
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/mapping/pager/recovery_attempt.rs"]
mod tests;

impl crate::basis::mapping::NestLocator<'_> {
    pub fn recovery_request_at(
        self,
        index: usize,
    ) -> Result<Option<(RecoveryAttempt, RecoveryAddress, RecoveryDecision)>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            if index >= state.pager.requests.capacity() {
                return Err(Error::Capacity);
            }
            Ok(state
                .pager
                .request_at(index)
                .filter(|(_, r)| r.deck.nest() == nest)
                .map(|(attempt, r)| (attempt, r.terms(), r.decision())))
        })?
    }
}
