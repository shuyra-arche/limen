//! Prepaid requests and exact attempts. A publication result has its own
//! lifetime, independent of the Memo, native leaf and source reservation.
use crate::{
    basis::{
        cell::{Rights, UseId},
        flat::{BoundSource, HeldAt, Publication},
        nest::{DeckId, DeckPermit, Error, MemoId, NestId, NestStorage, SpanId, ViewId},
        pend::{self, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration, UseTarget},
    },
    utils::{
        identity::treaty::{Generation, Key, Slot},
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

#[derive(Clone, Copy)]
pub(crate) struct Request<Grant = Registration> {
    pub(crate) attempt: RecoveryAttempt,
    pub(crate) terms: RecoveryAddress,
    pub(crate) delivered: bool,
    pub(crate) decision: RecoveryDecision,
    pub(crate) grant: Option<Grant>,
    observers: usize,
}

impl Request<RegisteredUse> {
    pub(super) fn grant_locator(&self) -> Option<Registration> {
        self.grant.as_ref().map(RegisteredUse::locator)
    }

    fn locator(&self) -> Request {
        Request {
            attempt: self.attempt,
            terms: self.terms,
            delivered: self.delivered,
            decision: self.decision,
            grant: self.grant_locator(),
            observers: self.observers,
        }
    }
}

/// Only a vacant position needs to remember its last request generation.
/// Retrying an occupied request advances its attempt, never its position.
enum Position {
    Vacant(Option<Generation>),
    Occupied(Request<RegisteredUse>),
}

/// Request acknowledgement and final Memo removal return independent
/// obligations, even when both were paid for by the same storage entry.
pub(super) struct Entry {
    request: Position,
    origin: Option<(MemoId, HeldAt, Publication)>,
}

impl Entry {
    fn current(&self) -> Option<&Request<RegisteredUse>> {
        match &self.request {
            Position::Vacant(_) => None,
            Position::Occupied(request) => Some(request),
        }
    }

    fn current_mut(&mut self) -> Option<&mut Request<RegisteredUse>> {
        match &mut self.request {
            Position::Vacant(_) => None,
            Position::Occupied(request) => Some(request),
        }
    }
}

pub struct RecoveryRequests<const N: usize>([Entry; N]);

impl<const N: usize> RecoveryRequests<N> {
    pub const fn new() -> Self {
        Self(
            [const {
                Entry {
                    request: Position::Vacant(None),
                    origin: None,
                }
            }; N],
        )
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
                let Position::Vacant(last) = entry.request else {
                    return None;
                };
                let generation = Generation::next(last)?;
                let slot = Slot::new(index).expect("paid request");
                Some(RecoveryRequestId(Key::new(nest, slot, generation)))
            })
            .ok_or(Error::Capacity)
    }

    fn original_request(&self, id: RecoveryRequestId) -> Option<&Request<RegisteredUse>> {
        self.requests
            .get(id.0.slot().index())
            .and_then(Entry::current)
            .filter(|request| request.attempt.request == id)
    }

    pub(super) fn request(
        &self,
        attempt: RecoveryAttempt,
    ) -> Result<&Request<RegisteredUse>, Error> {
        let request = self.original_request(attempt.request).ok_or(Error::Gone)?;
        if request.attempt.generation != attempt.generation {
            return Err(Error::Gone);
        }
        Ok(request)
    }

    pub(crate) fn request_snapshot(&self, attempt: RecoveryAttempt) -> Result<Request, Error> {
        self.request(attempt).map(|request| request.locator())
    }

    pub(crate) fn has_memo_origin_capacity(&self) -> bool {
        self.requests.iter().any(|entry| entry.origin.is_none())
    }

    pub(in crate::basis::nest) fn waiting_on(&self, span: SpanId) -> Option<RecoveryAttempt> {
        self.requests
            .iter()
            .filter_map(Entry::current)
            .find(|r| r.terms.span == span && r.grant.is_some())
            .map(|r| r.attempt)
    }
    pub(crate) fn content_origin(
        &self,
        memo: MemoId,
    ) -> Option<(crate::basis::flat::HeldAt, crate::basis::flat::Publication)> {
        self.requests.iter().find_map(|e| {
            e.origin
                .filter(|v| v.0 == memo)
                .map(|(_, at, publication)| (at, publication))
        })
    }
    pub(in crate::basis::nest) fn settle_memo_origin(&mut self, memo: MemoId) {
        if let Some(entry) = self
            .requests
            .iter_mut()
            .find(|entry| entry.origin.is_some_and(|origin| origin.0 == memo))
        {
            entry.origin = None;
        }
    }

    fn original_request_mut(
        &mut self,
        id: RecoveryRequestId,
    ) -> Option<&mut Request<RegisteredUse>> {
        self.requests
            .get_mut(id.0.slot().index())
            .and_then(Entry::current_mut)
            .filter(|r| r.attempt.request == id)
    }

    fn request_mut(
        &mut self,
        attempt: RecoveryAttempt,
    ) -> Result<&mut Request<RegisteredUse>, Error> {
        let current = self
            .original_request_mut(attempt.request)
            .ok_or(Error::Gone)?;
        if current.attempt.generation != attempt.generation {
            return Err(Error::Gone);
        }
        Ok(current)
    }
}

impl super::super::State {
    /// Called at the original joint publication after all admission and
    /// capacity checks. The retained origin and request decision belong here.
    pub(crate) fn publish_recovery_result(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        view: ViewId,
        revision: u64,
        new_memo: bool,
    ) {
        if new_memo {
            self.recovery
                .requests
                .iter_mut()
                .find(|entry| entry.origin.is_none())
                .expect("prepaid memo origin")
                .origin = Some((view.memo(), input.held, input.publication));
        }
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
        if original.decision == RecoveryDecision::Waiting {
            original.decision = RecoveryDecision::Cancelled;
        }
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
        if !state.entry.is_fresh() || !state.recovery.requests.is_empty() {
            return Err(Error::State);
        }
        state.recovery.requests = &mut storage.0;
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
        let mut space =
            TurnWorkspace::<{ 1 + BoundSource::TURNS + HOLDING_TURNS + pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS + 2 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        admission.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            admission.commit(held).map(|request| request.attempt)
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
            && r.decision == RecoveryDecision::Waiting
        {
            r.decision = RecoveryDecision::Cancelled;
        }
    }

    pub(crate) fn cancel_original_request(&self, id: RecoveryRequestId) -> Result<(), Error> {
        let attempt = self
            .state
            .acquire(|s| s.recovery.original_request(id).map(|r| r.attempt))?;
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
        let request = state.recovery.request_mut(attempt)?;
        request.observers = request.observers.checked_add(1).ok_or(Error::Capacity)?;
        Ok(())
    }

    pub(crate) fn release_recovery_observation(
        &self,
        held: &mut TurnAccess<'_>,
        attempt: RecoveryAttempt,
    ) {
        // Retry replaces an attempt without recycling its request position.
        let state = held.access(&self.state).expect("original Nest");
        let request = state
            .recovery
            .original_request_mut(attempt.request)
            .expect("retained recovery request");
        request.observers = request
            .observers
            .checked_sub(1)
            .expect("original observation");
    }

    /// An independent handler may replace only an undecided attempt.
    pub fn retry_recovery(
        &self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        let retry = self.prepare_retry(attempt)?;
        if retry.original.delivered {
            // A trusted Copy successor must also update the Unit and deliver
            // its new descriptor in the same commit as this generation.
            return Err(Error::Scope);
        }
        let mut space = TurnWorkspace::<{ 1 + BoundSource::TURNS + 2 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS + 2 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        retry.plan(&mut plan)?;
        plan.acquire(mode, |held| retry.commit(held))?
    }

    pub(super) fn prepare_retry(&self, attempt: RecoveryAttempt) -> Result<Retry<'_>, Error> {
        self.state.acquire(|state| {
            let original = state.recovery.request_snapshot(attempt)?;
            Ok(Retry {
                nest: self,
                original,
                source: state.check_recovery_address(original.terms)?.source,
                reservation: state
                    .address
                    .spans
                    .authorization(original.terms.span)?
                    .ok_or(Error::State)?,
                grant: original.grant.ok_or(Error::Shut)?,
            })
        })?
    }

    pub fn cancel_recovery(
        &self,
        attempt: RecoveryAttempt,
        mode: TurnMode,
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
            let r = held
                .access(&self.state)
                .expect("request")
                .recovery
                .request(attempt)?;
            if r.grant_locator() != grant {
                return Err(Error::Busy);
            }
            if let Some(g) = grant {
                g.unregister(held).map_err(Error::Pend)?;
            }
            let r = held
                .access(&self.state)
                .expect("request")
                .recovery
                .request_mut(attempt)?;
            r.grant = None;
            if r.decision == RecoveryDecision::Waiting {
                r.decision = RecoveryDecision::Cancelled;
            }
            Ok(r.decision)
        })?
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
        plan.acquire(TurnMode::Slow, |held| {
            let r = held
                .access(&self.state)
                .expect("request")
                .recovery
                .request(attempt)?;
            if original == RecoveryDecision::Waiting
                || r.decision != original
                || r.grant_locator() != grant
            {
                return Err(Error::State);
            }
            if r.observers != 0 {
                return Err(Error::Busy);
            }
            if let Some(g) = grant {
                g.unregister(held).map_err(Error::Pend)?;
            }
            held.access(&self.state).expect("request").recovery.requests
                [attempt.request.0.slot().index()]
            .request = Position::Vacant(Some(attempt.request.0.generation()));
            Ok(())
        })?
    }
}

pub(super) struct RequestAdmission<'a> {
    nest: &'a NestStorage,
    terms: RecoveryAddress,
    source: BoundSource,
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
    ) -> Result<&'turn mut Request<RegisteredUse>, Error> {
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
        slot.request = Position::Occupied(Request {
            attempt,
            terms,
            decision: RecoveryDecision::Waiting,
            grant: Some(grant),
            delivered: false,
            observers: 0,
        });
        Ok(slot.current_mut().expect("published request"))
    }
}

pub(super) struct Retry<'a> {
    pub(super) nest: &'a NestStorage,
    pub(super) original: Request,
    source: BoundSource,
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
            .check_bound(held, self.nest, self.original.terms.span)
            .map_err(Error::Flat)?;
        self.grant.check_admission(held).map_err(Error::Pend)?;
        self.reservation
            .check_admission(held)
            .map_err(Error::Pend)?;
        let state = held.access(&self.nest.state).expect("original Nest");
        state.check_recovery_address(self.original.terms)?;
        let r = state.recovery.request_mut(self.original.attempt)?;
        if r.delivered != self.original.delivered {
            return Err(Error::Scope);
        }
        if r.decision != RecoveryDecision::Waiting || r.grant_locator() != Some(self.grant) {
            return Err(Error::State);
        }
        r.attempt.generation =
            Generation::next(Some(r.attempt.generation)).ok_or(Error::Exhausted)?;
        Ok(r.attempt)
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
            Ok(state
                .recovery
                .requests
                .get(index)
                .ok_or(Error::Capacity)?
                .current()
                .filter(|r| r.attempt.request.0.scope() == nest)
                .map(|r| (r.attempt, r.terms, r.decision)))
        })?
    }
}
