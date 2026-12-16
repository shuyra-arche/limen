//! Capture an authorized User request and park its original continuation.

use limen_treaty::{
    model::Handle,
    reply::{Phase, Tag, Transport},
    routing::{Buffer, Form, Kind, Receipt, Request, Selector},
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
    units::contract::{Input, RegisterError},
    units::request::{self, Contract, Grant, History, Incoming, Operation},
    utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

mod identify;
mod receipt;
use identify::discover_route;
pub(super) fn routed(current: &Current, word: u64, words: [u64; 6]) -> [u64; 3] {
    let selector = Selector::decode(word).expect("classified selector");
    let result = match selector.kind() {
        Kind::Request => request(current, selector, words),
        Kind::Recall | Kind::Forget => match Receipt::capture(selector, words) {
            Ok(Receipt::Identify(candidate)) => return identify::reply(current, candidate),
            Ok(Receipt::Access(access)) => receipt::reply(current, access),
            Err(_) => Err(Refusal::Invalid),
        },
    };
    result.unwrap_or_else(Refusal::words)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refusal {
    Unpublished(Transport),
    Invalid,
    Denied,
    Stale,
    Busy,
    Capacity,
    Expired,
    AlreadyPublished,
    Sequence,
    Address,
    Unsupported,
}

impl Refusal {
    fn words(self) -> [u64; 3] {
        let phase = match self {
            Self::Unpublished(_) => Phase::Unpublished,
            _ => Phase::Unobserved,
        };
        [Tag::new(self.transport(), phase).encode(), 0, 0]
    }

    // Only while the authorized Route still proves the exact successor.
    fn unpublished(self) -> Self {
        Self::Unpublished(self.transport())
    }

    fn transport(self) -> Transport {
        match self {
            Self::Unpublished(transport) => transport,
            Self::Invalid => Transport::Invalid,
            Self::Denied => Transport::Denied,
            Self::Stale => Transport::Stale,
            Self::Busy => Transport::Busy,
            Self::Capacity => Transport::Capacity,
            Self::Expired => Transport::Expired,
            Self::AlreadyPublished => Transport::AlreadyPublished,
            Self::Sequence => Transport::InvalidSequence,
            Self::Address => Transport::Address,
            Self::Unsupported => Transport::Unsupported,
        }
    }
}

impl From<History> for Refusal {
    fn from(error: History) -> Self {
        match error {
            History::InvalidSequence => Self::Sequence,
            History::Expired => Self::Expired,
            History::AlreadyPublished => Self::AlreadyPublished,
            History::SlotOccupied | History::DecisionPending | History::AlreadyResolved => {
                Self::Busy
            }
            History::ObserverCapacity => Self::Capacity,
            History::Closed => Self::Denied,
        }
    }
}
impl From<SourceError> for Refusal {
    fn from(error: SourceError) -> Self {
        match error {
            SourceError::Acquire(error) => error.into(),
            SourceError::Cage(error) => error.into(),
            SourceError::Pend(error) => error.into(),
            _ => Self::Denied,
        }
    }
}

impl From<cage::Error> for Refusal {
    fn from(error: cage::Error) -> Self {
        match error {
            cage::Error::StaleHandle | cage::Error::StaleBinding | cage::Error::Gone => Self::Stale,
            cage::Error::Capacity | cage::Error::IdentityExhausted => Self::Capacity,
            cage::Error::Acquire(error) => error.into(),
            cage::Error::Pend(error) => error.into(),
            _ => Self::Denied,
        }
    }
}

impl From<pend::Error> for Refusal {
    fn from(error: pend::Error) -> Self {
        match error {
            pend::Error::Acquire(error) => error.into(),
            pend::Error::Exhausted => Self::Stale,
            pend::Error::Capacity
            | pend::Error::IdentityExhausted
            | pend::Error::OrdinalExhausted => Self::Capacity,
            _ => Self::Denied,
        }
    }
}

impl From<request::Error> for Refusal {
    fn from(error: request::Error) -> Self {
        match error {
            request::Error::Acquire(error) => error.into(),
            request::Error::Cage(error) => error.into(),
            request::Error::Pend(error) => error.into(),
            request::Error::IdentityExhausted => Self::Capacity,
            request::Error::Unsupported => Self::Unsupported,
            _ => Self::Denied,
        }
    }
}
impl From<CurrentError> for Refusal {
    fn from(error: CurrentError) -> Self {
        match error {
            CurrentError::Acquire(error) | CurrentError::Room(room::Error::Acquire(error)) => {
                error.into()
            }
            CurrentError::Room(room::Error::Busy) => Self::Busy,
            CurrentError::Room(room::Error::Capacity | room::Error::IdentityExhausted) => {
                Self::Capacity
            }
            CurrentError::Gone => Self::Stale,
            CurrentError::Unsupported => Self::Unsupported,
            _ => Self::Denied,
        }
    }
}
impl From<TurnAcquireError> for Refusal {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Capacity,
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Denied,
        }
    }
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
    let original = discover_route(&grant)?;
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
        // Closure and slot occupancy are checked only after replay classification.
        route
            .check_next(words[1])
            .map_err(|history| match history {
                History::Closed | History::SlotOccupied => Refusal::from(history).unpublished(),
                _ => history.into(),
            })?;
        if selector.form() == Form::Buffer && !route.supports_inspect() {
            return Err(Refusal::Unsupported.unpublished());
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
                let (operation, output) = result.map_err(Refusal::unpublished)?;
                (operation, Some(output))
            }
            None => (
                capture_register(contract, selector, words).map_err(Refusal::unpublished)?,
                None,
            ),
        };
        let request = Incoming {
            call,
            cage: entry_grant_cage(current, held).map_err(Refusal::unpublished)?,
            entry,
            pend,
            operation,
        };

        let context = running
            .park_call(current, held)
            .map_err(|error| Refusal::from(error).unpublished())?;
        original
            .original(held, call.unit().binding())
            .expect("original route")
            .publish_request(words[1], request, selector.form());
        Ok((context, output))
    })?;

    // The saved output position stays on this original cooperative stack.
    let result = unsafe { running.leave_call(current, context) }?;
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
    plan.include(&current.room.state);
    plan.acquire(TurnMode::Slow, operation)?
}

fn capture_register(
    contract: Contract,
    selector: Selector,
    words: [u64; 6],
) -> Result<Operation, Refusal> {
    let request = Request::capture(selector, words).map_err(|_| Refusal::Invalid)?;
    Ok(contract.capture(&request)?)
}

impl From<RegisterError> for Refusal {
    fn from(error: RegisterError) -> Self {
        match error {
            RegisterError::Invalid => Refusal::Invalid,
            RegisterError::Unsupported => Refusal::Unsupported,
        }
    }
}

fn capture_buffer(
    current: &Current,
    contract: Contract,
    selector: Selector,
    words: [u64; 6],
) -> Result<(Operation, Output), Refusal> {
    let buffers = Request::capture(selector, words)
        .and_then(|request| request.buffers())
        .map_err(|_| Refusal::Invalid)?;
    let operation = contract.capture_buffer(buffers.input, UserInput(current))?;
    Ok((operation, Output::prepare(current, buffers.output)?))
}

struct UserInput<'a>(&'a Current);

impl Input for UserInput<'_> {
    type Error = Refusal;

    fn read_into(self, address: u64, out: &mut [u64]) -> Result<(), Refusal> {
        self.0
            .read_mapped_words(address, out)
            .map_err(buffer_refusal)
    }
    fn read<const N: usize>(self, address: u64) -> Result<[u64; N], Refusal> {
        self.0.read_user_buffer(address).map_err(buffer_refusal)
    }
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
        // The continuation can retain at most this many output words.
        if capacity > crate::basis::unit::RETURN_WORDS as u64 * 8 {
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

    fn write(self, current: &Current, tag: Tag, words: &[u64]) -> [u64; 3] {
        let bytes = core::mem::size_of_val(words) as u64;
        if self.capacity < bytes {
            return [tag.with_transport(Transport::OutputSize).encode(), bytes, 0];
        }
        if current
            .write_user_output(self.position.expect("nonempty output"), words)
            .is_err()
        {
            return [tag.with_transport(Transport::Address).encode(), 0, 0];
        }
        [tag.encode(), bytes, 0]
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
    match result {
        CallResult::Register(words) => words,
        CallResult::Buffer(body) => match output {
            Ok(Some(output)) => output.write(current, body.tag, body.words()),
            Ok(None) => unreachable!("original Call form"),
            Err(error) => [body.tag.with_transport(error.transport()).encode(), 0, 0],
        },
    }
}

#[cfg(test)]
#[path = "../../../../tests/entry/call.rs"]
mod tests;
