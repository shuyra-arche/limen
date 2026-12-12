//! The fixed-local execution charge and its original machine meter.
pub mod entry;
pub mod settlement;

use {
    crate::{
        basis::{
            room::{self, FundId, Occupancy, Room},
            unit,
        },
        cross::{continuation, park::DeadlineError},
        utils::sync::treaty::TurnAcquireError,
    },
    metal::{
        interrupt::treaty::StopFailure,
        processor::treaty::{self, DispatchSet, LocalExecution, ProcessorId},
    },
};

/// The local Fund owns its exact admitted stop profile; an observed
/// dispatcher or a similarly shaped address environment alone is not enough.
pub(in crate::cross) fn dispatcher(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), FundError> {
    continuation::check_dispatchers(room, dispatchers).map_err(Reason::from)?;
    let (processor, local) = dispatchers
        .resident_dispatcher()
        .map_err(super::Error::from)?;
    let native = local
        .accounting()
        .qualification()
        .map(|qualification| qualification.native);
    let Some(native) = native else {
        // A retired Fund stays Gone even after its dispatcher is attached
        // for ordinary execution. The absence of a timer is not its identity.
        room.state
            .acquire(|state| state.fund(processor, fund).map(|_| ()))
            .map_err(Reason::from)?
            .map_err(Reason::from)?;
        return Err(Reason::State.into());
    };
    if !treaty::stop_ready_in(native) {
        return Err(Reason::Protection.into());
    }
    Ok((processor, local))
}

/// Refusal at the original funded machine or Room transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Acquire(TurnAcquireError),
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    Protection,
    Timing,
    State,
    Unsupported,
    Budget,
    Occupancy(super::Error),
}

impl From<super::Error> for Reason {
    fn from(error: super::Error) -> Self {
        match error {
            super::Error::Acquire(error) => Self::Acquire(error),
            super::Error::Busy => Self::Busy,
            super::Error::Capacity => Self::Capacity,
            super::Error::IdentityExhausted => Self::IdentityExhausted,
            super::Error::Gone => Self::Gone,
            super::Error::Protection => Self::Protection,
            super::Error::State => Self::State,
            super::Error::Unsupported => Self::Unsupported,
            other => Self::Occupancy(other),
        }
    }
}

impl From<room::Error> for Reason {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Timing => Self::Timing,
            room::Error::Budget => Self::Budget,
            other => super::Error::from(other).into(),
        }
    }
}

impl From<TurnAcquireError> for Reason {
    fn from(error: TurnAcquireError) -> Self {
        super::Error::from(error).into()
    }
}

impl From<continuation::Error> for Reason {
    fn from(error: continuation::Error) -> Self {
        super::Error::from(error).into()
    }
}

impl From<unit::Error> for Reason {
    fn from(error: unit::Error) -> Self {
        super::Error::from(error).into()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FundError {
    Execution(Reason),
    Timer(StopFailure),
    /// The original Sign deadline service, independent of the current charge.
    Deadline(crate::cross::park::Error),
}

impl From<Reason> for FundError {
    fn from(value: Reason) -> Self {
        Self::Execution(value)
    }
}

impl From<super::Error> for FundError {
    fn from(error: super::Error) -> Self {
        Self::Execution(error.into())
    }
}

impl From<StopFailure> for FundError {
    fn from(value: StopFailure) -> Self {
        Self::Timer(value)
    }
}

impl From<DeadlineError<StopFailure>> for FundError {
    fn from(value: DeadlineError<StopFailure>) -> Self {
        match value {
            DeadlineError::Execution(error) => Self::Deadline(error),
            DeadlineError::Timer(error) => Self::Timer(error),
        }
    }
}
