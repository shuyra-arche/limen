//! Fixed Execution requests use the original Route slot and native Call Park.

use limen_treaty::{
    model::Handle,
    routing::{Buffer, Form, InspectRoute, Kind, Request, Selector},
};

use {
    crate::{
        basis::{
            cage,
            pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess},
            room::{self, Occupancy, Room},
            service::{
                self, Contract, Decision, Grant, History, Incoming, Observed, Operation,
                RecallWait, Rejection, RouteAccess,
            },
            unit::{self, CallResult, UnitPermit, UnitRights},
        },
        cross::{
            admission,
            continuation::{Current, Error as CurrentError, UserOutput, check_dispatchers},
            holding::{Admission, HoldingSource, SourceError},
        },
        utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::processor::treaty::DispatchSet,
};

use super::{ExecutionProvider, identify::discover_route};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refusal {
    Invalid,
    Denied,
    Stale,
    Busy,
    Expired,
    AlreadyPublished,
    Sequence,
    Address,
    Unsupported,
}

impl Refusal {
    fn words(self) -> [u64; 3] {
        [
            match self {
                Self::Invalid => 2,
                Self::Denied => 3,
                Self::Stale => 4,
                Self::Busy => 5,
                Self::Expired => 7,
                Self::AlreadyPublished => 8,
                Self::Sequence => 9,
                Self::Address => 10,
                Self::Unsupported => 12,
            },
            0,
            0,
        ]
    }
}

impl From<History> for Refusal {
    fn from(error: History) -> Self {
        match error {
            History::InvalidSequence => Self::Sequence,
            History::Expired => Self::Expired,
            History::AlreadyPublished => Self::AlreadyPublished,
            History::Busy => Self::Busy,
            History::Closed => Self::Denied,
        }
    }
}
impl From<SourceError> for Refusal {
    fn from(error: SourceError) -> Self {
        match error {
            SourceError::Acquire(_) | SourceError::Cage(cage::Error::Acquire(_)) => Self::Busy,
            SourceError::Cage(
                cage::Error::StaleHandle | cage::Error::StaleBinding | cage::Error::Gone,
            ) => Self::Stale,
            SourceError::Pend(error) => error.into(),
            _ => Self::Denied,
        }
    }
}
impl From<pend::Error> for Refusal {
    fn from(error: pend::Error) -> Self {
        match error {
            pend::Error::Acquire(_) => Self::Busy,
            pend::Error::Exhausted => Self::Stale,
            _ => Self::Denied,
        }
    }
}
impl From<service::Error> for Refusal {
    fn from(error: service::Error) -> Self {
        match error {
            service::Error::Acquire(_) => Self::Busy,
            service::Error::Cage(cage::Error::Gone) => Self::Stale,
            _ => Self::Denied,
        }
    }
}
impl From<CurrentError> for Refusal {
    fn from(error: CurrentError) -> Self {
        match error {
            CurrentError::Acquire(_) | CurrentError::Room(room::Error::Busy) => Self::Busy,
            CurrentError::Gone => Self::Stale,
            CurrentError::Unsupported => Self::Unsupported,
            _ => Self::Denied,
        }
    }
}
impl From<TurnAcquireError> for Refusal {
    fn from(_: TurnAcquireError) -> Self {
        Self::Busy
    }
}

pub(in crate::cross) fn reply(current: &Current, selector: Selector, words: [u64; 6]) -> [u64; 3] {
    let answer = match selector.kind() {
        Kind::Request => request(current, selector, words),
        Kind::Recall | Kind::Forget => receipt(current, selector, words),
    };
    answer.unwrap_or_else(Refusal::words)
}

#[inline(never)]
fn request(current: &Current, selector: Selector, words: [u64; 6]) -> Result<[u64; 3], Refusal> {
    let running = current.running()?;
    running.check_leave()?;
    let call = running.occupancy;
    let cage = current.cage_source()?.ok_or(Refusal::Denied)?;
    let destination = Handle::from_word(words[0]).ok_or(Refusal::Invalid)?;
    let entry = cage.resolve_wire(destination)?;
    let grant = HoldingSource::<Grant>::from((cage, entry)).discover()?;
    let original = discover_route(&grant).map_err(|error| match error.tag() {
        4 => Refusal::Stale,
        5 => Refusal::Busy,
        _ => Refusal::Denied,
    })?;
    let check = |held: &mut TurnAccess<'_>| {
        held.access(&current.room.state)
            .ok_or(Refusal::Denied)?
            .check_continuing(call)
            .map_err(CurrentError::from)?;
        let entry_grant = grant.holding(held)?;
        let route = entry_grant.resolve(held)?.request_route()?;
        if route != original {
            return Err(Refusal::Denied);
        }
        // Replay of the original sequence never accesses caller body words.
        let route = original.original(held, call.unit().binding())?;
        let _ = route.next(words[1])?;
        if selector.form() == Form::Buffer && !route.supports_inspect() {
            return Err(Refusal::Unsupported);
        }
        Ok::<_, Refusal>((entry_grant.pend_id(), route.contract))
    };
    let plan_route = |plan: &mut TurnPlan<'_, '_>| {
        original.plan(plan);
        Ok(())
    };
    let captured = if selector.form() == Form::Buffer {
        call_turn(current, &grant, plan_route, check)?;
        Some(capture_buffer(current, selector, words))
    } else {
        None
    };
    let (context, output) = call_turn(current, &grant, plan_route, |held| {
        // The same check also wins over a failed capture after the gap.
        let (pend, contract) = check(held)?;
        let (operation, output) = match captured {
            Some(result) => (Operation::Inspect, Some(result?)),
            None => (capture_register(contract, selector, words)?, None),
        };
        let request = Incoming {
            call,
            cage: entry_grant_cage(current, held)?,
            entry,
            pend,
            operation,
        };

        let (units, room) = held
            .access_pair(&current.units.state, &current.room.state)
            .ok_or(Refusal::Denied)?;
        if !running
            .local
            .on_stack(units.stack_range(call.unit()).map_err(CurrentError::from)?)
        {
            return Err(Refusal::Denied);
        }
        let (_, context) = units.live(call.unit()).map_err(CurrentError::from)?;
        let slot = units.call_park(call).map_err(CurrentError::from)?;
        room.park_call(call).map_err(CurrentError::from)?;
        slot.publish();
        original
            .original(held, call.unit().binding())
            .expect("original route")
            .next(words[1])
            .expect("preflighted request")
            .publish(request, selector.form());
        Ok((context, output))
    })?;

    // The saved output position stays on this original cooperative stack.
    unsafe { running.local.leave(call, context) };
    let result = current.resume_with(|units| units.take_call(call))?;
    Ok(return_result(current, Ok(output), result))
}

/// Each authority check returns its Turns and pins before user copy or leave.
#[inline(never)]
fn call_turn<R>(
    current: &Current,
    grant: &Admission<Grant>,
    plan_route: impl FnOnce(&mut TurnPlan<'_, '_>) -> Result<(), Refusal>,
    operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Refusal>,
) -> Result<R, Refusal> {
    let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    plan_route(&mut plan)?;
    grant.plan_authority(&mut plan)?;
    let _ = plan.insert(&current.room.state);
    plan.acquire(TurnMode::Slow, operation)?
}

fn capture_register(
    contract: Contract,
    selector: Selector,
    words: [u64; 6],
) -> Result<Operation, Refusal> {
    let (operation, [subject, unused1, unused2]) = Request::capture(selector, words)
        .and_then(|request| request.register())
        .map_err(|_| Refusal::Invalid)?;
    if operation.get() != 4 {
        return Err(Refusal::Unsupported);
    }
    if unused1 != 0 || unused2 != 0 {
        return Err(match contract {
            Contract::Execution => Refusal::Invalid,
            Contract::Sign => Refusal::Unsupported,
        });
    }
    let target = Handle::from_word(subject).ok_or(Refusal::Invalid)?;
    Ok(match contract {
        Contract::Execution => Operation::Submit(target),
        Contract::Sign => Operation::SignWait(target),
    })
}

fn capture_buffer(
    current: &Current,
    selector: Selector,
    words: [u64; 6],
) -> Result<Output, Refusal> {
    let buffers = Request::capture(selector, words)
        .and_then(|request| request.buffers())
        .map_err(|_| Refusal::Invalid)?;
    let input = buffers.input.range();
    if input.end - input.start != 16 {
        return Err(Refusal::Invalid);
    }
    let captured = current
        .read_user_buffer(input.start)
        .map_err(buffer_refusal)?;
    if captured[0] == 0 {
        return Err(Refusal::Invalid);
    }
    if captured[0] != InspectRoute::OPERATION {
        return Err(Refusal::Unsupported);
    }
    InspectRoute::capture(&captured).map_err(|_| Refusal::Invalid)?;
    Output::prepare(current, buffers.output)
}

fn buffer_refusal(error: CurrentError) -> Refusal {
    match error {
        CurrentError::Acquire(_) | CurrentError::Room(room::Error::Busy) => Refusal::Busy,
        _ => Refusal::Address,
    }
}

struct Output {
    position: Option<UserOutput>,
    capacity: u64,
}

impl Output {
    fn prepare(current: &Current, buffer: Option<Buffer>) -> Result<Self, Refusal> {
        let Some(span) = buffer.map(Buffer::range) else {
            return Ok(Self {
                position: None,
                capacity: 0,
            });
        };
        let capacity = span.end - span.start;
        // This profile appoints exactly forty bytes, not an arbitrary page.
        if capacity > InspectRoute::OUTPUT_BYTES {
            return Err(Refusal::Address);
        }
        Ok(Self {
            position: Some(
                current
                    .prepare_user_output(span.start, capacity)
                    .map_err(buffer_refusal)?,
            ),
            capacity,
        })
    }

    fn write<const N: usize>(self, current: &Current, tag: u64, words: [u64; N]) -> [u64; 3] {
        let bytes = (N * 8) as u64;
        if self.capacity < bytes {
            return [tag | 11, bytes, 0];
        }
        if current
            .write_user_output(self.position.expect("nonempty output"), words)
            .is_err()
        {
            return [tag | 10, 0, 0];
        }
        [tag, bytes, 0]
    }
}

fn entry_grant_cage(
    current: &Current,
    held: &mut TurnAccess<'_>,
) -> Result<cage::CageLocator, Refusal> {
    let units = held.access(&current.units.state).ok_or(Refusal::Denied)?;
    let (binding, _) = units.live(current.id()).map_err(CurrentError::from)?;
    Ok(binding.cage.as_ref().ok_or(Refusal::Denied)?.reference())
}

fn result_for(decision: Decision, buffer: bool, body: bool) -> CallResult {
    if buffer && body {
        match decision {
            Decision::Inspected(body) => return CallResult::Inspected(body),
            Decision::Rejected(reason) => return CallResult::RejectedBuffer(reason as u64),
            Decision::Wait(words) => return CallResult::WaitBuffer(words),
            Decision::Done => (),
        }
    }
    CallResult::Register(decision.words(body))
}

fn return_result(
    current: &Current,
    output: Result<Option<Output>, Refusal>,
    result: CallResult,
) -> [u64; 3] {
    fn write<const N: usize>(
        current: &Current,
        output: Result<Option<Output>, Refusal>,
        tag: u64,
        words: [u64; N],
    ) -> [u64; 3] {
        match output {
            Ok(Some(output)) => output.write(current, tag, words),
            Ok(None) => unreachable!("original Call form"),
            Err(error) => [tag | error.words()[0], 0, 0],
        }
    }
    match result {
        CallResult::Register(words) => words,
        CallResult::Inspected(body) => write(current, output, 4 << 16, body.words()),
        CallResult::RejectedBuffer(reason) => write(current, output, 3 << 16, [reason, 0]),
        CallResult::WaitBuffer(words) => write(current, output, 4 << 16, words),
    }
}

enum ReceiptReply {
    Immediate(CallResult),
    Wait { body: bool },
    Parked(&'static metal::processor::treaty::Continuation),
}

#[inline(never)]
fn receipt(current: &Current, selector: Selector, words: [u64; 6]) -> Result<[u64; 3], Refusal> {
    let [wire, sequence, mode, x, y, z] = words;
    let buffer = selector.form() == Form::Buffer;
    let forget = selector.kind() == Kind::Forget;
    if z != 0 || (!buffer && (x != 0 || y != 0)) || (if forget { mode != 0 } else { mode > 1 }) {
        return Err(Refusal::Invalid);
    }
    let span = Buffer::decode(x, y).map_err(|_| Refusal::Invalid)?;
    let running = current.running()?;
    let call = running.occupancy;
    let cage = current.cage_source()?.ok_or(Refusal::Denied)?;
    let entry = cage.resolve_wire(Handle::from_word(wire).ok_or(Refusal::Invalid)?)?;
    let source = HoldingSource::<Grant>::from((cage, entry)).discover()?;
    let found = call_turn(
        current,
        &source,
        |_| Ok(()),
        |held| Ok(source.holding(held)?.resolve(held)?),
    )?;
    let check = |held: &mut TurnAccess<'_>, prepared: Option<&Result<Option<Output>, Refusal>>| {
        held.access(&current.room.state)
            .ok_or(Refusal::Denied)?
            .check_continuing(call)
            .map_err(CurrentError::from)?;
        let holding = source.holding(held)?;
        let checked = holding.resolve(held)?;
        let (route, body) =
            checked.receipt(held, call.unit().binding(), if forget { 4 } else { 1 })?;
        if forget {
            return Ok(ReceiptReply::Immediate(CallResult::Register(
                route.forget(sequence)?,
            )));
        }
        if !body && span.is_some() {
            return Err(Refusal::Invalid);
        }
        let phase = match route.observe(sequence)? {
            Observed::Resolved(decision) => {
                return Ok(ReceiptReply::Immediate(result_for(decision, buffer, body)));
            }
            Observed::Received => 1,
            Observed::Admitted => 2,
        };
        if mode == 0 {
            return Ok(ReceiptReply::Immediate(CallResult::Register([
                phase << 16,
                0,
                0,
            ])));
        }
        let Some(output) = prepared else {
            return Ok(ReceiptReply::Wait { body });
        };
        if let Err(error) = output {
            return Err(*error);
        }
        let _ = route.reserve_observation(sequence)?;
        let cage = entry_grant_cage(current, held)?;
        let (units, room) = held
            .access_pair(&current.units.state, &current.room.state)
            .ok_or(Refusal::Denied)?;
        if !running
            .local
            .on_stack(units.stack_range(call.unit()).map_err(CurrentError::from)?)
        {
            return Err(Refusal::Denied);
        }
        let (_, context) = units.live(call.unit()).map_err(CurrentError::from)?;
        let park = units.call_park(call).map_err(CurrentError::from)?;
        room.park_call(call).map_err(CurrentError::from)?;
        park.publish();
        checked
            .receipt(held, call.unit().binding(), 1)
            .expect("authorized Receipt")
            .0
            .reserve_observation(sequence)
            .expect("reserved observation")
            .publish(RecallWait {
                call,
                cage,
                entry,
                holding,
                buffer,
            });
        Ok(ReceiptReply::Parked(context))
    };
    let observe = |prepared| {
        call_turn(
            current,
            &source,
            |plan| Ok(found.plan_receipt(plan)?),
            |held| check(held, prepared),
        )
    };
    match observe(None)? {
        ReceiptReply::Immediate(result) => {
            let output = match result {
                CallResult::Register(_) => Ok(None),
                _ => Output::prepare(current, span).map(Some),
            };
            Ok(return_result(current, output, result))
        }
        ReceiptReply::Wait { body } => {
            let output = if buffer && body {
                Output::prepare(current, span).map(Some)
            } else {
                Ok(None)
            };
            running.check_leave()?;
            let reply = observe(Some(&output))?;
            let result = match reply {
                ReceiptReply::Immediate(result) => result,
                ReceiptReply::Parked(context) => {
                    unsafe { running.local.leave(call, context) };
                    current.resume_with(|units| units.take_call(call))?
                }
                ReceiptReply::Wait { .. } => unreachable!("original observation preparation"),
            };
            Ok(return_result(current, output, result))
        }
        ReceiptReply::Parked(_) => unreachable!("observation requires preparation"),
    }
}

#[derive(Clone, Copy)]
struct Inputs {
    route: HoldingAccess<Grant>,
    subject: Option<HoldingAccess<UnitPermit>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceError {
    Route(service::Error),
    Room(room::Error),
    Unit(unit::Error),
    Acquire(TurnAcquireError),
    WrongDispatcher,
    Sign(crate::basis::sign::GrantError),
    WaitState,
}

impl From<crate::basis::sign::WaitError> for ServiceError {
    fn from(_: crate::basis::sign::WaitError) -> Self {
        Self::WaitState
    }
}

impl From<service::Error> for ServiceError {
    fn from(error: service::Error) -> Self {
        Self::Route(error)
    }
}
impl From<room::Error> for ServiceError {
    fn from(error: room::Error) -> Self {
        Self::Room(error)
    }
}
impl From<unit::Error> for ServiceError {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}
impl From<TurnAcquireError> for ServiceError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl ExecutionProvider {
    /// Advance the original request and a pending execution return.
    pub fn service_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, ServiceError> {
        let committed = self.commit_call(route, room, dispatchers)?;
        let returned = self.recover_call(route, room, dispatchers)?;
        Ok(committed || returned)
    }

    pub(super) fn check_dispatcher(
        &self,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<(), ServiceError> {
        room.check_scope(self.units.scope)?;
        check_dispatchers(room, dispatchers).map_err(|_| ServiceError::WrongDispatcher)?;
        dispatchers
            .resident_dispatcher()
            .map_err(|_| ServiceError::WrongDispatcher)?;
        Ok(())
    }

    /// Commit at most one original effect and its immutable decision under
    /// the same Turn. A later dispatcher owns only the remaining returns.
    pub fn commit_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, ServiceError> {
        self.check_dispatcher(room, dispatchers)?;
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&room.state);
        let pending = plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            let pending = original
                .pending()
                .filter(|(_, request)| !matches!(request.operation, Operation::SignWait(_)));
            if let (Some(_), Some((call, _))) = (pending, original.initial()) {
                held.access(&room.state)
                    .expect("Room")
                    .call_departed(call)?;
            }
            Ok::<_, ServiceError>(pending)
        })??;
        let Some(pending @ (_, request)) = pending else {
            return Ok(false);
        };
        let inputs = self.discover_call(request)?;
        let mut work = TurnWorkspace::<{ 2 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
        let inputs = inputs.and_then(|inputs| {
            inputs
                .route
                .plan_authority(&mut plan)
                .map_err(reject_pend)?;
            if let Some(subject) = inputs.subject {
                subject.plan_authority(&mut plan).map_err(reject_pend)?;
            }
            Ok(inputs)
        });
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if original.pending() != Some(pending) {
                return Ok(false);
            }
            let initial = original.initial();
            let open = original.admit().and_then(|()| match request.operation {
                Operation::Inspect if !original.supports_inspect() => Err(Rejection::Unsupported),
                _ => Ok(()),
            });
            let authority = open
                .and(inputs)
                .and_then(|inputs| self.admit_call(route, held, request, inputs));
            let (units, room) = held
                .access_pair(&self.units.state, &room.state)
                .ok_or(ServiceError::WrongDispatcher)?;
            if let Some((call, _)) = initial {
                room.call_departed(call)?;
                let _ = units.call_recipient(call)?;
            }
            let decision = match authority {
                Ok(None) => Decision::Inspected(self.describe_route(route.id())),
                Ok(Some(target)) => match admission::submit_held(units, room, target) {
                    Ok(_) => Decision::Done,
                    Err(error) => Decision::Rejected(reject_admission(error)),
                },
                Err(error) => Decision::Rejected(error),
            };
            route
                .work(held, &self.supply)
                .expect("qualified route")
                .resolve(pending, decision);
            Ok(true)
        })?
    }

    /// Recover a committed return from the provider's retained record,
    /// or close a revoked observation. This path cannot admit business work.
    pub fn recover_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, ServiceError> {
        self.check_dispatcher(room, dispatchers)?;
        let mut probe = TurnWorkspace::<3>::new();
        let mut plan = probe.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
        let (returned, observer) = plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if let (Some((call, form)), Some(decision)) = (original.initial(), original.decision())
            {
                let result = result_for(decision, form == Form::Buffer, true);
                self.deliver_return(route, room, held, call, result)?;
                Ok::<_, ServiceError>((true, None))
            } else {
                Ok((false, original.observer()))
            }
        })??;
        let Some(observer) = observer else {
            return Ok(returned);
        };

        let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
        observer.cage.plan(&mut plan);
        let authority = match observer.holding.plan_authority(&mut plan) {
            Ok(()) => true,
            Err(pend::Error::Exhausted | pend::Error::Receiver | pend::Error::Revoked) => false,
            Err(error) => return Err(service::Error::from(error).into()),
        };
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if original.observer() != Some(observer) {
                return Ok(false);
            }
            let decision = original.decision();
            let body = if authority {
                self.observer_body(route, held, observer)
            } else {
                Err(Rejection::Denied)
            };
            let result = match (body, decision) {
                (Err(_), _) => CallResult::Register(Refusal::Denied.words()),
                (Ok(body), Some(decision)) => result_for(decision, observer.buffer, body),
                (Ok(_), None) => return Ok(false),
            };
            self.deliver_return(route, room, held, observer.call, result)?;
            Ok(true)
        })?
    }

    fn deliver_return(
        &self,
        route: &RouteAccess,
        room: &Room,
        held: &mut TurnAccess<'_>,
        call: Occupancy,
        result: CallResult,
    ) -> Result<(), ServiceError> {
        let (units, room) = held
            .access_pair(&self.units.state, &room.state)
            .expect("original owners");
        room.call_departed(call)?;
        units.call_recipient(call)?.publish(result);
        room.settle_call(call).expect("actual departed Call");
        route
            .work(held, &self.supply)
            .expect("original Route")
            .finish_return(call);
        Ok(())
    }

    /// Withdraw the exact departed call's admission without cancelling its
    /// original business request or another Unit's observation.
    pub fn withdraw_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        call: Occupancy,
    ) -> Result<(), ServiceError> {
        room.check_scope(self.units.scope)?;
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let original = route.work(held, &self.supply)?;
            if !original
                .initial()
                .is_some_and(|(occupancy, _)| occupancy == call)
                && !original
                    .observer()
                    .is_some_and(|observer| observer.call == call)
            {
                return Err(room::Error::Gone.into());
            }
            let (units, room) = held
                .access_pair(&self.units.state, &room.state)
                .expect("original owners");
            let recipient = units.call_recipient(call)?;
            room.withdraw_call(call)?;
            recipient.publish(CallResult::Register([13, 0, 0]));
            route
                .work(held, &self.supply)
                .expect("original Route")
                .finish_return(call);
            Ok(())
        })?
    }

    fn observer_body(
        &self,
        route: &RouteAccess,
        held: &mut TurnAccess<'_>,
        observer: RecallWait,
    ) -> Result<bool, Rejection> {
        let proof = self.call_cage(held, observer.call.unit(), observer.cage)?;
        let holding = observer
            .cage
            .holding::<Grant>(held, observer.entry, Some(proof))
            .map_err(reject_cage)?;
        if holding != observer.holding {
            return Err(Rejection::Denied);
        }
        let grant = holding.resolve(held).map_err(reject_pend)?;
        if !route.matches_grant(grant) {
            return Err(Rejection::Denied);
        }
        grant
            .observation(observer.call.unit().binding(), 1)
            .map_err(|_| Rejection::Denied)
    }

    fn discover_call(&self, request: Incoming) -> Result<Result<Inputs, Rejection>, ServiceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.units.state);
        Ok(plan.acquire(TurnMode::Slow, |held| {
            let binding = self.call_cage(held, request.call.unit(), request.cage)?;
            let route = request
                .cage
                .holding::<Grant>(held, request.entry, Some(binding))
                .map_err(reject_cage)?;
            let subject = match request.operation {
                Operation::Inspect | Operation::SignWait(_) => None,
                Operation::Submit(target) => {
                    let word = request
                        .cage
                        .wire_handle(held, target, Some(binding))
                        .map_err(reject_cage)?;
                    Some(
                        request
                            .cage
                            .holding::<UnitPermit>(held, word, Some(binding))
                            .map_err(reject_cage)?,
                    )
                }
            };
            Ok(Inputs { route, subject })
        })?)
    }

    pub(super) fn call_cage(
        &self,
        held: &mut TurnAccess<'_>,
        unit: unit::UnitId,
        cage: cage::CageLocator,
    ) -> Result<cage::BindingRef, Rejection> {
        let units = held.access(&self.units.state).ok_or(Rejection::Stale)?;
        let (binding, _) = units.live(unit).map_err(|_| Rejection::Stale)?;
        let binding = binding.cage.as_ref().ok_or(Rejection::Stale)?;
        if binding.reference() != cage {
            return Err(Rejection::Stale);
        }
        Ok(binding.proof())
    }

    pub(super) fn check_route(
        &self,
        owner: &RouteAccess,
        held: &mut TurnAccess<'_>,
        request: Incoming,
        discovered: HoldingAccess<Grant>,
    ) -> Result<cage::BindingRef, Rejection> {
        let binding = self.call_cage(held, request.call.unit(), request.cage)?;
        let route = request
            .cage
            .holding::<Grant>(held, request.entry, Some(binding))
            .map_err(reject_cage)?;
        if route != discovered
            || route.pend_id() != request.pend
            || !owner.matches_route(
                route
                    .resolve(held)
                    .map_err(reject_pend)?
                    .request_route()
                    .map_err(|_| Rejection::Denied)?,
            )
        {
            return Err(Rejection::Denied);
        }
        Ok(binding)
    }

    fn admit_call(
        &self,
        owner: &RouteAccess,
        held: &mut TurnAccess<'_>,
        request: Incoming,
        inputs: Inputs,
    ) -> Result<Option<unit::UnitId>, Rejection> {
        let binding = self.check_route(owner, held, request, inputs.route)?;
        let Operation::Submit(target) = request.operation else {
            return Ok(None);
        };
        let subject = request
            .cage
            .wire_handle(held, target, Some(binding))
            .map_err(reject_cage)?;
        let subject = request
            .cage
            .holding::<UnitPermit>(held, subject, Some(binding))
            .map_err(reject_cage)?;
        if Some(subject) != inputs.subject {
            return Err(Rejection::Stale);
        }
        let permit = subject.resolve(held).map_err(reject_pend)?;
        if !permit.rights().contains(UnitRights::SUBMIT) {
            return Err(Rejection::Denied);
        }
        Ok(Some(permit.unit()))
    }
}

pub(super) fn reject_cage(error: cage::Error) -> Rejection {
    match error {
        cage::Error::TypeMismatch | cage::Error::WrongAudience => Rejection::Denied,
        _ => Rejection::Stale,
    }
}

pub(super) fn reject_pend(error: pend::Error) -> Rejection {
    match error {
        pend::Error::Exhausted => Rejection::Stale,
        pend::Error::Capacity => Rejection::Capacity,
        _ => Rejection::Denied,
    }
}

fn reject_admission(error: admission::Error) -> Rejection {
    match error {
        admission::Error::Capacity | admission::Error::IdentityExhausted => Rejection::Capacity,
        admission::Error::Unsupported => Rejection::Unsupported,
        admission::Error::Busy => Rejection::Busy,
        admission::Error::Gone => Rejection::Stale,
        _ => Rejection::NotAdmitted,
    }
}
