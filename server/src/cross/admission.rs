//! Admit the exact live Unit to its Room under both owners' Turns.
use crate::cross::continuation::{UnitPool, with_unit_room};
use crate::cross::holding::{
    SourceError,
    unit::{AuthorizationError, with_permit},
};
use crate::{
    basis::{
        room::{self, AdmissionId, Class, Room, RoomState},
        unit::{self, KernelBinding, Pool, Records, UnitId, UnitPermit, UnitRights},
    },
    cross::holding::HoldingSource,
    utils::sync::treaty::{TurnAcquireError, TurnMode},
};

/// The exact admission or its original authorization did not qualify.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Denied,
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    UnitNotLive,
    Protection,
    Unsupported,
    Unit(unit::Error),
    Room(room::Error),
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

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Acquire(error) => error.into(),
            room::Error::Busy => Self::Busy,
            room::Error::Capacity => Self::Capacity,
            room::Error::IdentityExhausted => Self::IdentityExhausted,
            room::Error::Gone => Self::Gone,
            room::Error::Unsupported => Self::Unsupported,
            other => Self::Room(other),
        }
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Gone => Self::Gone,
            unit::Error::NotLive => Self::UnitNotLive,
            other => Self::Unit(other),
        }
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<AuthorizationError> for Error {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Source(error) => Self::Source(error),
            AuthorizationError::Denied => Self::Denied,
        }
    }
}

pub fn submit<Entry, Native, Material, Supply>(
    units: &Pool<KernelBinding<Entry, Native>, Material, Supply>,
    room: &Room,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    with_unit_room(units, room, |units, room| submit_held(units, room, unit))
}

pub(crate) fn submit_held<Entry, Native, Material, Supply>(
    units: &mut Records<KernelBinding<Entry, Native>, Material, Supply>,
    room: &mut RoomState,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    let (input, _) = units.submission(unit, None)?.ok_or(room::Error::State)?;
    Ok(room.admit(input)?)
}

#[cfg(limen_target)]
pub(crate) fn submit_first_held(
    units: &mut crate::basis::unit::Units<crate::cross::continuation::KernelBinding>,
    room: &mut RoomState,
    unit: UnitId,
    first: &crate::basis::unit::FirstAdmission,
    service: &'static dyn crate::cross::continuation::FirstEnter,
) -> Result<AdmissionId, Error> {
    let (input, entry) = units
        .submission(unit, Some(first))?
        .ok_or(room::Error::State)?;
    let crate::cross::continuation::ExecutionEntry::User8004(program) = entry else {
        return Err(Error::Denied);
    };
    if program.initial.is_some() {
        return Err(Error::Denied);
    }
    // Under the same Unit/Room Turn, transfer the dependency into the
    // original continuation. Failed admission leaves both fields untouched.
    let admission = room.admit(input)?;
    program.initial = Some(service);
    Ok(admission)
}

pub fn submit_with_permit<'a, Entry, Native, Material, Supply>(
    units: &Pool<KernelBinding<Entry, Native>, Material, Supply>,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<AdmissionId, Error> {
    with_permit(
        units,
        Some(room),
        source,
        UnitRights::SUBMIT,
        mode,
        |unit, held| {
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("Unit and Room");
            submit_held(units, room, unit)
        },
    )
}

/// Release an exact Ready admission of an ordinary cooperative Unit.
/// The Unit retains its stack, original bindings and any settled return.
/// Dispatch under a later admission checks the original execution environment.
pub fn withdraw_ready(
    units: &UnitPool,
    room: &Room,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        let started = room.ready_started(unit, admission)?;
        let (binding, continuation) = units.live(unit)?;
        if binding.class != Class::Ordinary || binding.extension.is_some() {
            return Err(Error::Unsupported);
        }
        if binding.fault().is_some() {
            return Err(Error::Unsupported);
        }
        // The exact Ready placement under both Turns excludes native writes
        // and a concurrent entry. Async recovery belongs to its original admission.
        if unsafe { continuation.suspended() } {
            return Err(Error::Unsupported);
        }
        if started {
            units.retain_stack(unit).expect("validated live Unit");
        }
        room.cancel_ready(unit).expect("validated exact Ready");
        Ok(())
    })
}
