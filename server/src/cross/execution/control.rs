//! Unit inspection and grant delivery through the original installed Pend.
use super::Error;
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        pend::{self, DeliveryMode, HOLDING_PINS, HoldingAccess},
        room::Room,
        unit::{End, Lifecycle, MemberPage, Pool, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        HoldingSource,
        holding::SourceError,
        holding::{Admission, CAGE_AUTHORITY_TURNS},
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Source(SourceError::Pend(error))
    }
}

pub(super) fn authorize(
    source: &Admission<UnitPermit>,
    held: &mut TurnAccess<'_>,
    rights: UnitRights,
) -> Result<(UnitId, HoldingAccess<UnitPermit>), Error> {
    let holding = source.holding(held)?;
    let permit = holding.resolve(held)?;
    if !permit.rights().contains(rights) {
        return Err(Error::Denied);
    }
    Ok((permit.unit(), holding))
}

pub(super) fn with_permit<'a, Binding, Material, Supply, R>(
    units: &Pool<Binding, Material, Supply>,
    room: Option<&Room>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    rights: UnitRights,
    mode: TurnMode,
    operation: impl FnOnce(UnitId, &mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 2 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    plan.insert(&units.state).expect("target Unit");
    if let Some(room) = room {
        room.check_scope(units.scope)?;
        plan.insert(&room.state).expect("original Room");
    }
    source.plan_authority(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, rights)?;
        operation(unit, held)
    })?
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
                    Lifecycle::Live => Inspection::Live,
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

/// Deliver an additional holding of the same branch to an exact Cage receiver.
pub fn share_permit_to_cage<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    deliver(units, source, owner, receive, DeliveryMode::Share, mode)
}

/// Move the original holding to an exact Cage receiver. Any subsequent use of
/// the released source position must revalidate its old generation.
pub fn transfer_permit_to_cage<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    deliver(units, source, owner, receive, DeliveryMode::Transfer, mode)
}

fn deliver<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    delivery: DeliveryMode,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    let receiver = owner.delivery(receive)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 1 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    receiver.plan(&mut plan);
    source.plan_authority(&mut plan)?;
    plan.acquire(mode, |held| {
        let source = source.holding(held)?;
        if source.resolve(held)?.unit().scope() != units.scope {
            return Err(Error::Gone);
        }
        Ok(receiver.deliver(held, source, delivery)?)
    })?
}
