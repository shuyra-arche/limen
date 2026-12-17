//! Prepaid requests and exact attempts. A publication result has its own
//! lifetime, independent of the Memo, native leaf and source reservation.
use crate::{
    basis::{
        cell::{Rights, UseId},
        flat::{HeldAt, Publication, RecoveryWindow},
        nest::{DeckId, DeckPermit, Error, MemoId, NestId, NestStorage, SpanId, ViewId},
        pend::{self, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration, UseTarget},
    },
    utils::{
        identity::treaty::{Generation, Key, LocalPosition, Slot},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
use limen_treaty::model::NestAddress;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryRequestId(Key<NestId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryAttempt {
    pub request: RecoveryRequestId,
    generation: Generation,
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
    pub access: UseId,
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

/// The request position supplies its slot and generation. Its Deck fixes
/// the original Nest even when that generation has retired. Only the
/// independent attempt number changes on retry.
pub(crate) struct Request {
    attempt: Generation,
    pub(crate) terms: RecoveryAddress,
    pub(super) delivered: bool,
    pub(crate) decision: RecoveryDecision,
    grant: Option<RegisteredUse>,
}

impl Request {
    fn cancel_pending(&mut self) {
        if self.decision == RecoveryDecision::Waiting {
            self.decision = RecoveryDecision::Cancelled;
        }
    }

    pub(crate) fn grant_locator(&self) -> Option<Registration> {
        self.grant.as_ref().map(RegisteredUse::locator)
    }

    fn at(&self, request: RecoveryRequestId) -> RecoveryAttempt {
        RecoveryAttempt {
            request,
            generation: self.attempt,
        }
    }
}

pub(super) type Position = LocalPosition<Option<Request>, usize>;

/// N request positions and an independent limit of N recovered Memos.
/// Acknowledgement can recycle a request while its Memo is still live.
pub struct RecoveryRequests<const N: usize> {
    requests: [Position; N],
}

impl<const N: usize> RecoveryRequests<N> {
    pub const fn new() -> Self {
        Self {
            requests: [const {
                Position {
                    generation: None,
                    audience: 0,
                    state: None,
                }
            }; N],
        }
    }
}
impl<const N: usize> Default for RecoveryRequests<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl super::RecoveryState {
    fn next_request(&self, nest: NestId) -> Result<RecoveryRequestId, Error> {
        self.requests
            .iter()
            .enumerate()
            .find_map(|(index, entry)| {
                if entry.state.is_some() {
                    return None;
                }
                let generation = entry.next_generation()?;
                let slot = Slot::new(index).expect("paid request");
                Some(RecoveryRequestId(Key::new(nest, slot, generation)))
            })
            .ok_or(Error::Capacity)
    }

    fn request_at(&self, index: usize) -> Option<(RecoveryAttempt, &Request)> {
        let position = self.requests.get(index)?;
        let request = position.state.as_ref()?;
        let id = RecoveryRequestId(Key::new(
            request.terms.deck.nest(),
            Slot::new(index).expect("prepaid request"),
            position.generation.expect("issued request"),
        ));
        Some((request.at(id), request))
    }

    fn original_request(&self, id: RecoveryRequestId) -> Option<&Request> {
        let (attempt, request) = self.request_at(id.0.slot().index())?;
        (attempt.request == id).then_some(request)
    }

    pub(crate) fn request(&self, attempt: RecoveryAttempt) -> Result<&Request, Error> {
        self.original_request(attempt.request)
            .filter(|r| r.attempt == attempt.generation)
            .ok_or(Error::Gone)
    }

    /// Discovery never copies the retained use or the observation count.
    pub(crate) fn request_snapshot(
        &self,
        attempt: RecoveryAttempt,
    ) -> Result<(RecoveryAddress, RecoveryDecision, Option<Registration>), Error> {
        let r = self.request(attempt)?;
        Ok((r.terms, r.decision, r.grant_locator()))
    }

    pub(in crate::basis::nest) fn waiting_on(&self, span: SpanId) -> Option<RecoveryAttempt> {
        (0..self.requests.len())
            .filter_map(|i| self.request_at(i))
            .find(|(_, r)| r.terms.span == span && r.grant.is_some())
            .map(|(attempt, _)| attempt)
    }

    fn original_position_mut(&mut self, id: RecoveryRequestId) -> Option<&mut Position> {
        self.original_request(id)?;
        self.requests.get_mut(id.0.slot().index())
    }

    fn original_request_mut(&mut self, id: RecoveryRequestId) -> Option<&mut Request> {
        self.original_position_mut(id)?.state.as_mut()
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
    pub(crate) fn publish_recovery_result(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        view: ViewId,
        revision: u64,
    ) {
        self.recovery
            .request_mut(attempt)
            .expect("original attempt")
            .decision = RecoveryDecision::Published {
            input,
            view,
            revision,
        };
    }

    pub(crate) fn revoke_recovery(
        &mut self,
        nest: NestId,
        target: UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(key) = nest.use_identity::<RecoveryRequestId>(target) else {
            return Ok(false);
        };
        let original = self
            .recovery
            .original_request_mut(RecoveryRequestId(key))
            .ok_or(Error::Scope)?;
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
        if state.entry.generation.is_some() || !state.recovery.requests.is_empty() {
            return Err(Error::State);
        }
        state.recovery.requests = &mut storage.requests;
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
        let admission = self.prepare_request(terms, permit)?;
        let mut space = TurnWorkspace::<
            { 1 + RecoveryWindow::TURNS + HOLDING_TURNS + pend::CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; RecoveryWindow::PINS + 2 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        admission.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            admission.commit(held).map(|(attempt, _)| attempt)
        })?
    }

    pub(super) fn prepare_request(
        &self,
        terms: RecoveryAddress,
        permit: HoldingAccess<DeckPermit>,
    ) -> Result<RequestAdmission<'_>, Error> {
        if !matches!(terms.access, Rights::READ | Rights::WRITE | Rights::EXECUTE) {
            return Err(Error::Scope);
        }
        let (source, reservation) = self.state.acquire(|state| {
            Ok::<_, Error>((
                state.check_recovery_address(terms)?.source,
                state
                    .address
                    .spans
                    .authorization(terms.span)?
                    .ok_or(Error::State)?,
            ))
        })??;
        Ok(RequestAdmission {
            nest: self,
            terms,
            source,
            reservation,
            permit,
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
        if let Some(r) = state.recovery.original_request_mut(id)
            && r.delivered
        {
            r.cancel_pending();
        }
    }

    pub(crate) fn cancel_original_request(&self, id: RecoveryRequestId) -> Result<(), Error> {
        let attempt = self
            .state
            .acquire(|s| s.recovery.original_request(id).map(|r| r.at(id)))?;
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
            .acquire(|state| Ok(state.recovery.request(attempt)?.decision))?
    }

    pub(crate) fn observe_recovery(
        &self,
        held: &mut TurnAccess<'_>,
        attempt: RecoveryAttempt,
    ) -> Result<(DeckId, RecoveryDecision), Error> {
        let state = held.access(&self.state).expect("original Nest");
        let request = state.recovery.request(attempt)?;
        Ok((request.terms.deck, request.decision))
    }

    pub(crate) fn retain_recovery_observation(
        &self,
        held: &mut TurnAccess<'_>,
        attempt: RecoveryAttempt,
    ) -> Result<(), Error> {
        let state = held.access(&self.state).expect("original Nest");
        state.recovery.request(attempt)?;
        state.recovery.requests[attempt.request.0.slot().index()]
            .retain(attempt.request.0.generation())
            .ok_or(Error::Capacity)
    }

    pub(crate) fn release_recovery_observation(
        &self,
        held: &mut TurnAccess<'_>,
        attempt: RecoveryAttempt,
    ) {
        // Retry replaces an attempt without recycling its request position.
        let state = held.access(&self.state).expect("original Nest");
        state
            .recovery
            .original_position_mut(attempt.request)
            .expect("retained recovery request")
            .release(attempt.request.0.generation());
    }

    /// An independent handler may replace only an undecided attempt.
    pub fn retry_recovery(
        &self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        let retry = self.prepare_retry(attempt)?;
        if retry.delivered {
            // A trusted Copy successor must also update the Unit and deliver
            // its new descriptor in the same commit as this generation.
            return Err(Error::Scope);
        }
        let mut space =
            TurnWorkspace::<{ 1 + RecoveryWindow::TURNS + 2 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; RecoveryWindow::PINS + 2 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        retry.plan(&mut plan)?;
        plan.acquire(mode, |held| retry.commit(held))?
    }

    pub(super) fn prepare_retry(&self, attempt: RecoveryAttempt) -> Result<Retry<'_>, Error> {
        self.state.acquire(|state| {
            let original = state.recovery.request(attempt)?;
            Ok(Retry {
                nest: self,
                attempt,
                terms: original.terms,
                delivered: original.delivered,
                source: state.check_recovery_address(original.terms)?.source,
                reservation: state
                    .address
                    .spans
                    .authorization(original.terms.span)?
                    .ok_or(Error::State)?,
                grant: original.grant_locator().ok_or(Error::Shut)?,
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
            let request = state.recovery.request(attempt)?;
            let RecoveryDecision::Published { view, .. } = request.decision else {
                return Err(Error::Scope);
            };
            if request.terms.deck.nest() != memo.nest() || view.memo() != memo {
                return Err(Error::Scope);
            }
            match state.address.memos.close(memo) {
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
            .acquire(|state| Ok::<_, Error>(state.recovery.request(attempt)?.grant_locator()))??;
        let mut space = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("request");
        if let Some(g) = grant {
            g.plan_retirement(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            let recovery = &held.access(&self.state).expect("request").recovery;
            let r = recovery.request(attempt)?;
            let decision = r.decision;
            if let Some(original) = acknowledge {
                if original == RecoveryDecision::Waiting
                    || decision != original
                    || r.grant_locator() != grant
                {
                    return Err(Error::State);
                }
                if recovery.requests[attempt.request.0.slot().index()].audience != 0 {
                    return Err(Error::Busy);
                }
            } else if r.grant_locator() != grant {
                return Err(Error::Busy);
            }
            if let Some(g) = grant {
                g.unregister(held).map_err(Error::Pend)?;
            }
            let recovery = &mut held.access(&self.state).expect("request").recovery;
            if acknowledge.is_some() {
                recovery.requests[attempt.request.0.slot().index()].state = None;
                Ok(decision)
            } else {
                let r = recovery.request_mut(attempt).expect("retained request");
                r.grant = None;
                r.cancel_pending();
                Ok(r.decision)
            }
        })?
    }
}

pub(super) struct RequestAdmission<'a> {
    nest: &'a NestStorage,
    terms: RecoveryAddress,
    source: RecoveryWindow,
    reservation: Registration,
    permit: HoldingAccess<DeckPermit>,
}
impl<'nest> RequestAdmission<'nest> {
    pub(super) fn plan(
        &self,
        plan: &mut crate::utils::sync::treaty::TurnPlan<'nest, '_>,
    ) -> Result<(), Error> {
        plan.insert(&self.nest.state).expect("original Nest");
        self.source.plan(plan).map_err(Error::Flat)?;
        self.reservation.plan_admission(plan).map_err(Error::Pend)?;
        self.permit.plan(plan).map_err(Error::Pend)?;
        Ok(())
    }

    // Fault delivery marks this exact record before releasing the Turn.
    pub(super) fn commit<'turn>(
        &'turn self,
        held: &'turn mut TurnAccess<'_>,
    ) -> Result<(RecoveryAttempt, &'turn mut Request), Error> {
        let Self {
            nest,
            terms,
            source,
            reservation,
            permit,
        } = *self;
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
        let request = state.recovery.next_request(terms.deck.nest())?;
        let prepared = permit
            .prepare_use(held, NestId::use_target::<RecoveryRequestId>(request.0))
            .map_err(Error::Pend)?;
        let grant = prepared.publish(held);
        let attempt = RecoveryAttempt {
            request,
            generation: Generation::FIRST,
        };
        let slot = &mut held
            .access(&nest.state)
            .expect("original Nest")
            .recovery
            .requests[request.0.slot().index()];
        assert!(slot.state.is_none() && slot.audience == 0);
        slot.advance(
            request.0.generation(),
            Some(Request {
                attempt: attempt.generation,
                terms,
                decision: RecoveryDecision::Waiting,
                grant: Some(grant),
                delivered: false,
            }),
        );
        Ok((attempt, slot.state.as_mut().expect("published request")))
    }
}

pub(super) struct Retry<'a> {
    pub(super) nest: &'a NestStorage,
    attempt: RecoveryAttempt,
    pub(super) terms: RecoveryAddress,
    pub(super) delivered: bool,
    source: RecoveryWindow,
    reservation: Registration,
    grant: Registration,
}
impl<'a> Retry<'a> {
    pub(super) fn plan(
        &self,
        plan: &mut crate::utils::sync::treaty::TurnPlan<'a, '_>,
    ) -> Result<(), Error> {
        plan.insert(&self.nest.state).expect("original Nest");
        self.source.plan(plan).map_err(Error::Flat)?;
        self.grant.plan_admission(plan).map_err(Error::Pend)?;
        self.reservation.plan_admission(plan).map_err(Error::Pend)
    }

    pub(super) fn commit(
        &self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    ) -> Result<RecoveryAttempt, Error> {
        self.source.validate(held).map_err(Error::Flat)?;
        self.source
            .check_bound(held, self.nest, self.terms.span)
            .map_err(Error::Flat)?;
        self.grant.check_admission(held).map_err(Error::Pend)?;
        self.reservation
            .check_admission(held)
            .map_err(Error::Pend)?;
        let state = held.access(&self.nest.state).expect("original Nest");
        state.check_recovery_address(self.terms)?;
        let r = state.recovery.request_mut(self.attempt)?;
        if r.delivered != self.delivered {
            return Err(Error::Scope);
        }
        if r.decision != RecoveryDecision::Waiting || r.grant_locator() != Some(self.grant) {
            return Err(Error::State);
        }
        r.attempt = Generation::next(Some(r.attempt)).ok_or(Error::Exhausted)?;
        Ok(r.at(self.attempt.request))
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/recovery_attempt.rs"]
mod tests;

impl crate::basis::nest::NestLocator<'_> {
    pub fn recovery_request_at(
        self,
        index: usize,
    ) -> Result<Option<(RecoveryAttempt, RecoveryAddress, RecoveryDecision)>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            if index >= state.recovery.requests.len() {
                return Err(Error::Capacity);
            }
            Ok(state
                .recovery
                .request_at(index)
                .filter(|(_, r)| r.terms.deck.nest() == nest)
                .map(|(attempt, r)| (attempt, r.terms, r.decision)))
        })?
    }
}
