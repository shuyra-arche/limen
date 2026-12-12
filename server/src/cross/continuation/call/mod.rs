//! Capture an authorized User request and park its original continuation.

use limen_treaty::{
    model::Handle,
    routing::{Buffer, Form, InspectRoute, Kind, Request, Selector},
};

use crate::{
    basis::{
        cage,
        pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
        room,
        unit::CallResult,
    },
    cross::{
        continuation::{Current, Error as CurrentError, UserOutput},
        holding::{Admission, HoldingSource, SourceError},
    },
    units::request::{
        self, Contract, Grant, History, Incoming, Observed, Operation, RecallWait, result_for,
    },
    utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

mod identify;
use identify::discover_route;
pub(super) use identify::reply as identify;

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
impl From<request::Error> for Refusal {
    fn from(error: request::Error) -> Self {
        match error {
            request::Error::Acquire(_) => Self::Busy,
            request::Error::Cage(cage::Error::Gone) => Self::Stale,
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

pub(super) fn reply(current: &Current, selector: Selector, words: [u64; 6]) -> [u64; 3] {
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
        let (_, contract) = call_turn(current, &grant, plan_route, check)?;
        Some(capture_buffer(current, contract, selector, words))
    } else {
        None
    };
    let (context, output) = call_turn(current, &grant, plan_route, |held| {
        // The same check also wins over a failed capture after the gap.
        let (pend, contract) = check(held)?;
        let (operation, output) = match captured {
            Some(result) => {
                let (operation, output) = result?;
                (operation, Some(output))
            }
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
    use limen_treaty::units::RegisterError;
    let request = Request::capture(selector, words).map_err(|_| Refusal::Invalid)?;
    contract.capture(&request).map_err(|error| match error {
        RegisterError::Invalid => Refusal::Invalid,
        RegisterError::Unsupported => Refusal::Unsupported,
    })
}

fn capture_buffer(
    current: &Current,
    contract: Contract,
    selector: Selector,
    words: [u64; 6],
) -> Result<(Operation, Output), Refusal> {
    use limen_treaty::units::{RegisterError, communication::interrupt};
    let buffers = Request::capture(selector, words)
        .and_then(|request| request.buffers())
        .map_err(|_| Refusal::Invalid)?;
    let input = buffers.input.range();
    if contract == Contract::Interrupt && input.end - input.start == interrupt::REARM_BYTES {
        let words = current
            .read_extended_request(input.start)
            .map_err(buffer_refusal)?;
        let request = interrupt::Operation::capture_rearm(words).map_err(|error| match error {
            RegisterError::Invalid => Refusal::Invalid,
            RegisterError::Unsupported => Refusal::Unsupported,
        })?;
        return Ok((
            Operation::Interrupt(request),
            Output::prepare(current, buffers.output)?,
        ));
    }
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
    Ok((
        Operation::Inspect,
        Output::prepare(current, buffers.output)?,
    ))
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
        CallResult::Buffer8 { tag, words } => write(current, output, u64::from(tag), words),
        CallResult::Buffer16 { tag, words } => write(current, output, u64::from(tag), words),
        CallResult::Buffer40 { tag, words } => write(current, output, u64::from(tag), words),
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
