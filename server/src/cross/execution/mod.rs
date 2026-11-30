//! Coordinates the existing cooperative Unit, Room and machine handoff.

mod admission;
mod cage;
mod current;
mod dispatch;
mod fund;
mod segment;
mod termination;
mod wait;
pub use admission::{
    EstablishError, EstablishFailure, attach, create, create_in_cage, create_local,
    create_migratable, establish, submit,
};
pub use cage::CageSource;
pub(crate) use cage::CapturedCageSource;
pub use current::Current;
pub use dispatch::{enter, enter_discardable_segment, enter_recoverable, observe_idle, vacate};
pub use fund::{
    ChargeSettlement, FundAttachFailure, FundConfig, FundError, FundEstablishFailure, PeriodKey,
    PeriodRecord, PeriodSettlement, PreparedFund, advance_funded_period, attach_fund,
    closed_funded_period, create_funded, create_funded_segment, enter_funded, funded_period,
    service_funded_deadlines, vacate_funded,
};
pub use segment::create_segment;
pub use termination::{finish_end, stop_dormant};
pub use wait::{DeadlineError, DeadlineProgress, service_deadlines};

use crate::{
    basis::{
        cage::Error as CageError,
        flat, nest, pend,
        room::{self, Occupancy, Room, RoomState},
        unit::{self, Units},
    },
    metal::{
        processor::treaty::{self, DispatchSet, Dispatcher, LocalExecution, ProcessorId},
        sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
    },
};

type Entry = fn(&mut Current) -> u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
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
    Cage(CageError),
    Flat(flat::Error),
    Nest(nest::Error),
    Pend(pend::Error),
    Budget,
}

impl From<CageError> for Error {
    fn from(error: CageError) -> Self {
        Self::Cage(error)
    }
}

impl From<flat::Error> for Error {
    fn from(error: flat::Error) -> Self {
        Self::Flat(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<nest::Error> for Error {
    fn from(error: nest::Error) -> Self {
        Self::Nest(error)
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
        }
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Busy => Self::Busy,
            room::Error::Capacity => Self::Capacity,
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
            TurnAcquireError::Capacity => Self::Capacity,
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Protection,
        }
    }
}

impl From<treaty::DispatchError> for Error {
    fn from(error: treaty::DispatchError) -> Self {
        match error {
            treaty::DispatchError::Bound => Self::Busy,
            treaty::DispatchError::Capacity => Self::Capacity,
            treaty::DispatchError::Context => Self::Protection,
            treaty::DispatchError::Gone => Self::Gone,
            treaty::DispatchError::Unsupported => Self::Unsupported,
        }
    }
}

/// The Unit's native cooperative entry and placement.
pub type KernelBinding = unit::KernelBinding<Entry>;

/// The Unit owner for trusted cooperative entries.
pub type UnitPool = unit::Pool<KernelBinding>;

fn check_dispatchers(room: &Room, dispatchers: &DispatchSet<Occupancy>) -> Result<(), Error> {
    if room.dispatchers != dispatchers.identity() {
        return Err(Error::Protection);
    }
    Ok(())
}

fn with_unit_room<R>(
    units: &UnitPool,
    room: &Room,
    operation: impl FnOnce(&mut Units<KernelBinding>, &mut RoomState) -> Result<R, Error>,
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

fn local(
    records: &'static [Dispatcher<Occupancy>],
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    treaty::try_current_processor().ok_or(Error::Protection)?;
    treaty::current(records).ok_or(Error::Unsupported)
}
