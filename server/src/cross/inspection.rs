//! Observe the original Unit and membership without exposing its native frame.
use super::{
    holding::HoldingSource,
    holding::{
        SourceError,
        unit::{AuthorizationError, with_permit},
    },
};
use crate::{
    basis::{
        room,
        unit::{self, End, Lifecycle, MemberPage, Pool, UnitId, UnitPermit, UnitRights},
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode},
};

/// The exact observation or its original authorization did not qualify.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Protection,
    Denied,
    Gone,
    Source(SourceError),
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

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Gone => Self::Gone,
            other => Self::Unit(other),
        }
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        Self::Room(error)
    }
}

/// The external result contains no privileged trap frame, page-table root,
/// fault address or Kernel instruction address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedEnd {
    Returned { value: u64 },
    Stopped,
    Faulted(crate::basis::unit::ExecutionFault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Inspection {
    Live,
    Ending,
    Ended(ObservedEnd),
}

pub fn inspect_with_permit<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<Inspection, Error> {
    with_permit(
        units,
        None,
        source,
        UnitRights::INSPECT,
        mode,
        |unit, held| {
            Ok(
                match held.access(&units.state).expect("Unit").lifecycle(unit)? {
                    Lifecycle::Living => Inspection::Live,
                    Lifecycle::Ending => Inspection::Ending,
                    Lifecycle::Ended(end) => Inspection::Ended(match end {
                        End::Returned { value } => ObservedEnd::Returned { value },
                        End::Cancelled => ObservedEnd::Stopped,
                        End::Faulted(fault) => ObservedEnd::Faulted(fault),
                    }),
                },
            )
        },
    )
}

pub fn inspect_members_with_permit<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    supervisor: UnitId,
    after: Option<UnitId>,
    output: &mut [Option<UnitId>],
    mode: TurnMode,
) -> Result<MemberPage, Error> {
    with_permit(
        units,
        None,
        source,
        UnitRights::MEMBERS,
        mode,
        |unit, held| {
            if supervisor != unit {
                return Err(Error::Denied);
            }
            Ok(held
                .access(&units.state)
                .expect("Unit")
                .members(unit, after, output)?)
        },
    )
}
