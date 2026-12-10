//! Fixed Execution requests use the original Route slot and native Call Park.

use limen_treaty::{
    model::Handle,
    routing::{Buffer, Form, InspectRoute, Kind, Request, Selector},
};

use crate::{
    basis::{
        cage,
        pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess},
        room::{self, Occupancy, Room},
        service::{self, Decision, Grant, History, Incoming, Operation, Rejection, RouteAccess},
        unit::{self, CallResult, UnitPermit, UnitRights},
    },
    cross::{
        admission,
        continuation::{BootOutput, Current, Error as CurrentError, check_dispatchers},
        holding::{HoldingSource, SourceError},
    },
    metal::{
        processor::treaty::DispatchSet,
        sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace},
    },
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
    let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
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
        Ok::<_, Refusal>(entry_grant.pend_id())
    };
    let captured = if selector.form() == Form::Buffer {
        let mut plan = work.plan_with_pins(&mut pins);
        original.plan(&mut plan);
        grant.plan_authority(&mut plan)?;
        let _ = plan.insert(&current.room.state);
        plan.acquire(TurnMode::Slow, check)??;
        Some(capture_buffer(current, selector, words))
    } else {
        None
    };
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan(&mut plan);
    grant.plan_authority(&mut plan)?;
    let _ = plan.insert(&current.room.state);
    let (context, output) = plan.acquire(TurnMode::Slow, |held| {
        // The same check also wins over a failed capture after the gap.
        let pend = check(held)?;
        let (operation, output) = match captured {
            Some(result) => (Operation::Inspect, Some(result?)),
            None => (capture_register(selector, words)?, None),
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
            .publish(request);
        Ok((context, output))
    })??;

    // All locks and pins are returned, not just the Turn callback. The
    // saved User capture stays on this original cooperative stack.
    drop(pins);
    unsafe { running.local.leave(call, context) };
    let result = current.resume_with(|units| units.take_call(call))?;
    Ok(match (output, result) {
        (None, CallResult::Register(words)) => words,
        (Some(output), CallResult::Inspected(body)) => output.write(current, 4 << 16, body.words()),
        (Some(output), CallResult::RejectedBuffer(reason)) => {
            output.write(current, 3 << 16, [reason, 0])
        }
        _ => unreachable!("original Call form"),
    })
}

fn capture_register(selector: Selector, words: [u64; 6]) -> Result<Operation, Refusal> {
    let (operation, [subject, unused1, unused2]) = Request::capture(selector, words)
        .and_then(|request| request.register())
        .map_err(|_| Refusal::Invalid)?;
    if operation.get() != 4 {
        return Err(Refusal::Unsupported);
    }
    if unused1 != 0 || unused2 != 0 {
        return Err(Refusal::Invalid);
    }
    let target = Handle::from_word(subject).ok_or(Refusal::Invalid)?;
    Ok(Operation::Submit(target))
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
        .read_boot_words(input.start)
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
    position: Option<BootOutput>,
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
                    .prepare_boot_output(span.start)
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
            .write_boot_output(self.position.expect("nonempty output"), words)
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

#[inline(never)]
fn receipt(current: &Current, selector: Selector, words: [u64; 6]) -> Result<[u64; 3], Refusal> {
    let [wire, sequence, mode, x, y, z] = words;
    let buffer = selector.form() == Form::Buffer;
    let forget = selector.kind() == Kind::Forget;
    if z != 0 || (!buffer && (x != 0 || y != 0)) || (if forget { mode != 0 } else { mode > 1 }) {
        return Err(Refusal::Invalid);
    }
    let span = Buffer::decode(x, y).map_err(|_| Refusal::Invalid)?;
    let occupancy = current.occupancy()?;
    let cage = current.cage_source()?.ok_or(Refusal::Denied)?;
    let local = cage.resolve_wire(Handle::from_word(wire).ok_or(Refusal::Invalid)?)?;
    let source = HoldingSource::<Grant>::from((cage, local)).discover()?;
    let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 4 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut discovery = work.plan_with_pins(&mut pins);
    source.plan_authority(&mut discovery)?;
    let found = discovery.acquire(TurnMode::Slow, |held| {
        source
            .holding(held)?
            .resolve(held)
            .map_err(SourceError::from)
    })??;
    let mut plan = work.plan_with_pins(&mut pins);
    source.plan_authority(&mut plan)?;
    found.plan_receipt(&mut plan)?;
    let _ = plan.insert(&current.room.state);
    let (immediate, observed) = plan.acquire(TurnMode::Slow, |held| {
        held.access(&current.room.state)
            .ok_or(Refusal::Denied)?
            .check_continuing(occupancy)
            .map_err(CurrentError::from)?;
        let checked = source.holding(held)?.resolve(held)?;
        let (route, body) =
            checked.receipt(held, occupancy.unit().binding(), if forget { 4 } else { 1 })?;
        if forget {
            Ok((route.forget(sequence)?, None))
        } else if !buffer {
            Ok((route.recall(sequence, mode == 1, body)?, None))
        } else if !body {
            if span.is_some() {
                return Err(Refusal::Invalid);
            }
            Ok((route.recall(sequence, mode == 1, false)?, None))
        } else {
            match route.observe(sequence, mode == 1)? {
                Some(decision) => Ok(([0; 3], Some(decision))),
                None => Ok(([1 << 16, 0, 0], None)),
            }
        }
    })??;
    drop(pins);
    let written = |tag, words, prepare: Result<Output, Refusal>| match prepare {
        Ok(output) => output.write(current, tag, words),
        Err(error) => [tag | error.words()[0], 0, 0],
    };
    // The immutable words are independently owed to this authorized
    // observation. Forget may now close future reads without erasing them.
    let output = || Output::prepare(current, span);
    Ok(match observed {
        None => immediate,
        Some(Decision::Done) => [4 << 16, 0, 0],
        Some(Decision::Inspected(body)) => written(4 << 16, body.words(), output()),
        Some(Decision::Rejected(reason)) => match output() {
            Ok(output) => output.write(current, 3 << 16, [reason as u64, 0]),
            Err(error) => [(3 << 16) | error.words()[0], 0, 0],
        },
    })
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
    /// Claim and complete at most one original Execution Call. The provider
    /// does not dereference userspace or borrow its supervisor stack.
    pub fn service_call(
        &self,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, ServiceError> {
        room.check_scope(self.units.scope)?;
        check_dispatchers(room, dispatchers).map_err(|_| ServiceError::WrongDispatcher)?;
        dispatchers
            .resident_dispatcher()
            .map_err(|_| ServiceError::WrongDispatcher)?;
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        route.plan_call(&mut plan);
        let _ = plan.insert(&room.state);
        let pending = plan.acquire(TurnMode::Slow, |held| {
            let pending = route.work(held, &self.supply)?.pending();
            if let Some((_, request)) = pending {
                held.access(&room.state)
                    .ok_or(ServiceError::WrongDispatcher)?
                    .call_departed(request.call)?;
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
            room.call_departed(request.call)?;
            // Check the recipient before attempting the real business effect.
            let _ = units.call_recipient(request.call)?;
            let decision = match authority {
                Ok(None) => Decision::Inspected(Self::describe_route(route.id())),
                Ok(Some(target)) => match admission::submit_held(units, room, target) {
                    Ok(_) => Decision::Done,
                    Err(error) => Decision::Rejected(reject_admission(error)),
                },
                Err(error) => Decision::Rejected(error),
            };
            units
                .call_recipient(request.call)
                .expect("checked original recipient")
                .publish(match decision {
                    Decision::Inspected(body) => CallResult::Inspected(body),
                    Decision::Rejected(reason) if request.operation == Operation::Inspect => {
                        CallResult::RejectedBuffer(reason as u64)
                    }
                    _ => CallResult::Register(decision.words(true)),
                });
            room.settle_call(request.call)
                .expect("actual departed Call");
            route
                .work(held, &self.supply)
                .expect("qualified route")
                .resolve(pending, decision);
            Ok(true)
        })?
    }

    fn discover_call(&self, request: Incoming) -> Result<Result<Inputs, Rejection>, ServiceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        request.cage.plan(&mut plan);
        let _ = plan.insert(&self.units.state);
        Ok(plan.acquire(TurnMode::Slow, |held| {
            let binding = self.original_cage(held, request)?;
            let route = request
                .cage
                .holding::<Grant>(held, request.entry, Some(binding))
                .map_err(reject_cage)?;
            let subject = match request.operation {
                Operation::Inspect => None,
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

    fn original_cage(
        &self,
        held: &mut TurnAccess<'_>,
        request: Incoming,
    ) -> Result<cage::BindingRef, Rejection> {
        let units = held.access(&self.units.state).ok_or(Rejection::Stale)?;
        let (binding, _) = units
            .live(request.call.unit())
            .map_err(|_| Rejection::Stale)?;
        let binding = binding.cage.as_ref().ok_or(Rejection::Stale)?;
        if binding.reference() != request.cage {
            return Err(Rejection::Stale);
        }
        Ok(binding.proof())
    }

    fn admit_call(
        &self,
        owner: &RouteAccess,
        held: &mut TurnAccess<'_>,
        request: Incoming,
        inputs: Inputs,
    ) -> Result<Option<unit::UnitId>, Rejection> {
        let binding = self.original_cage(held, request)?;
        let route = request
            .cage
            .holding::<Grant>(held, request.entry, Some(binding))
            .map_err(reject_cage)?;
        if route != inputs.route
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

fn reject_cage(error: cage::Error) -> Rejection {
    match error {
        cage::Error::TypeMismatch | cage::Error::WrongAudience => Rejection::Denied,
        _ => Rejection::Stale,
    }
}

fn reject_pend(error: pend::Error) -> Rejection {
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
