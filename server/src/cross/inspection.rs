//! Observe the original Unit and membership without exposing its native frame.
use super::{HoldingSource, execution::Error, holding::unit::with_permit};
use crate::{
    basis::unit::{End, Lifecycle, MemberPage, Pool, UnitId, UnitPermit, UnitRights},
    metal::sync::treaty::TurnMode,
};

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
