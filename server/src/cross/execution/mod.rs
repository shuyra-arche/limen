//! Coordinates the existing cooperative Unit, Room and machine handoff.

mod admission;
mod control;
pub mod creation;
mod current;
mod dispatch;
mod establishment;
pub mod fault;
mod fund;
mod schedule;
mod segment;
mod stop;
mod termination;
mod wait;
pub use admission::{submit, submit_with_permit, withdraw_ready};
pub use control::{
    Inspection, ObservedEnd, inspect_members_with_permit, inspect_with_permit,
    share_permit_to_cage, transfer_permit_to_cage,
};
pub use creation::immediate::{
    create, create_bound, create_in_cage, create_in_cpu_context, create_local, create_migratable,
    create_preemptible, create_stoppable, create_supervised, create_with_context_permit,
};
pub use current::Current;
pub use dispatch::{enter, enter_discardable_segment, enter_recoverable, vacate};
pub use establishment::attach;
#[cfg(limen_target)]
pub use establishment::{EstablishError, EstablishFailure, establish, establish_with_stacks};
pub use fault::end_page_fault;
pub use fund::{
    DetachedFund, FundAttachFailure, FundConfig, FundError, FundEstablishFailure, PreparedFund,
    advance_funded_period, attach_fund, begin_fund_detach, create_funded, create_funded_segment,
    detach_fund, enter_funded, service_funded_deadlines, vacate_funded, vacate_funded_with_sign,
};
pub use schedule::{Schedule, schedule};
pub use segment::create_segment;
pub use stop::{
    FundedStackRelease, Stop, stop_deadline_with_permit, stop_funded_ready_with_permit,
    stop_preempted_with_permit, stop_with_permit,
};
pub use termination::{finish_end, stop_dormant, stop_ready_fixed};
pub use wait::{
    DeadlineError, DeadlineProgress, QueueRegistrations, QueueSource, TickSource, WaitProgress,
    WaitSet, WaitSource, service_deadlines, service_wait_deadlines, service_waits, stop_wait,
    stop_wait_with_permit, withdraw_wait,
};

use crate::{
    basis::{
        cage::Error as CageError,
        flat, nest,
        room::{self, Occupancy, Room},
        sign::{GrantError, TickError},
        unit,
    },
    metal::{
        processor::treaty::{self, DispatchSet, Dispatcher, LocalExecution, ProcessorId},
        sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
    },
};

type Entry = fn(&mut Current) -> u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    UnitNotLive,
    UnitNotEnding,
    UnitNotEnded,
    Protection,
    Timing,
    State,
    Unsupported,
    Denied,
    Source(crate::cross::holding::SourceError),
    Cage(CageError),
    Copy(crate::basis::copy::Error),
    Issue(unit::first_issue::IssueError),
    Nest(nest::Error),
    Flat(flat::Error),
    Budget,
}

impl From<crate::basis::copy::Error> for Error {
    fn from(error: crate::basis::copy::Error) -> Self {
        match error {
            crate::basis::copy::Error::Acquire(error) => error.into(),
            crate::basis::copy::Error::Scope | crate::basis::copy::Error::Rights => Self::Denied,
            crate::basis::copy::Error::Gone => Self::Gone,
            crate::basis::copy::Error::Busy => Self::Busy,
            other => Self::Copy(other),
        }
    }
}

impl From<TickError> for Error {
    fn from(error: TickError) -> Self {
        match error {
            TickError::Acquire(error) => error.into(),
            TickError::Shutting | TickError::Gone => Self::Gone,
            TickError::Capacity => Self::Capacity,
            TickError::IdentityExhausted => Self::IdentityExhausted,
            TickError::State => Self::State,
            TickError::Denied => Self::Denied,
        }
    }
}

impl From<GrantError> for Error {
    fn from(error: GrantError) -> Self {
        match error {
            GrantError::Tick(error) => error.into(),
            GrantError::Pend(error) => error.into(),
            GrantError::Cage(error) => error.into(),
            GrantError::Rights => Self::Denied,
        }
    }
}

impl From<CageError> for Error {
    fn from(error: CageError) -> Self {
        Self::Cage(error)
    }
}

impl From<nest::Error> for Error {
    fn from(error: nest::Error) -> Self {
        Self::Nest(error)
    }
}

impl From<flat::Error> for Error {
    fn from(error: flat::Error) -> Self {
        match error {
            flat::Error::Acquire(error) => error.into(),
            flat::Error::Capacity => Self::Capacity,
            flat::Error::Gone => Self::Gone,
            other => Self::Flat(other),
        }
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Capacity => Self::Capacity,
            unit::Error::IdentityExhausted => Self::IdentityExhausted,
            unit::Error::Gone => Self::Gone,
            unit::Error::NotLive => Self::UnitNotLive,
            unit::Error::NotEnding => Self::UnitNotEnding,
            unit::Error::NotEnded => Self::UnitNotEnded,
            unit::Error::MembersRemaining | unit::Error::Inspected => Self::Busy,
            unit::Error::Inspection(error) => error.into(),
            unit::Error::Custody | unit::Error::PageSize | unit::Error::WaitResult => Self::State,
        }
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Acquire(error) => error.into(),
            room::Error::Dispatcher(error) => error.into(),
            room::Error::Busy => Self::Busy,
            room::Error::Capacity => Self::Capacity,
            room::Error::IdentityExhausted => Self::IdentityExhausted,
            room::Error::Gone => Self::Gone,
            room::Error::State => Self::State,
            room::Error::Unsupported => Self::Unsupported,
            room::Error::Budget => Self::Budget,
            room::Error::Timing => Self::Timing,
        }
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Acquire(error),
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Protection,
        }
    }
}

impl From<treaty::DispatchError> for Error {
    fn from(error: treaty::DispatchError) -> Self {
        match error {
            treaty::DispatchError::Bound | treaty::DispatchError::Busy => Self::Busy,
            treaty::DispatchError::Capacity => Self::Capacity,
            treaty::DispatchError::Context => Self::Protection,
            treaty::DispatchError::Gone => Self::Gone,
            treaty::DispatchError::Unsupported => Self::Unsupported,
        }
    }
}

fn with_unit_room<B, M, S, R>(
    units: &unit::Pool<B, M, S>,
    room: &room::Room,
    operation: impl FnOnce(&mut unit::Records<B, M, S>, &mut room::RoomState) -> Result<R, Error>,
) -> Result<R, Error> {
    room.check_scope(units.scope)?;
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    // Returning from a Unit must be able to commit its terminal leave
    // under contention. Queue in canonical order before changing either owner.
    plan.acquire(TurnMode::Slow, |held| {
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("complete Unit and Room plan");
        operation(units, room)
    })?
}

/// The Unit's native cooperative entry and placement.
pub type KernelBinding = unit::KernelBinding<Entry, crate::cross::mapping::internal::Binding>;

/// The Unit owner for trusted cooperative entries.
pub type UnitPool = unit::KernelPool<KernelBinding>;

fn check_dispatchers(room: &Room, dispatchers: &DispatchSet<Occupancy>) -> Result<(), Error> {
    if room.dispatchers != dispatchers.identity() {
        return Err(Error::Protection);
    }
    Ok(())
}

fn local(
    records: &'static [Dispatcher<Occupancy>],
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    treaty::try_current_processor().ok_or(Error::Protection)?;
    treaty::current(records).ok_or(Error::Unsupported)
}
