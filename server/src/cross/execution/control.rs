//! Unit service operations authorized by the original installed Pend.
use super::{Error, UnitPool, admission::submit_held};
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        pend::{self, DeliveryMode, HoldingAccess},
        room::{AdmissionId, Occupancy, Room},
        sign::{Sign, Tick},
        unit::{End, Lifecycle, MemberPage, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        HoldingSource,
        cage::SourceError,
        holding::{Admission, CAGE_HOLDING_TURNS},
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

fn with_permit<'a, R>(
    units: &UnitPool,
    room: Option<&Room>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    rights: UnitRights,
    mode: TurnMode,
    operation: impl FnOnce(UnitId, &mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 2 }>::new();
    let mut plan = work.plan();
    plan.insert(&units.state).expect("target Unit");
    if let Some(room) = room {
        room.check_scope(units.scope)?;
        plan.insert(&room.state).expect("original Room");
    }
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, rights)?;
        operation(unit, held)
    })?
}

pub fn submit_with_permit<'a>(
    units: &UnitPool,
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

/// The external result contains no privileged trap frame, page-table root,
/// fault address or Kernel instruction address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObservedEnd {
    Returned {
        value: u64,
    },
    Stopped,
    #[cfg(all(target_arch = "riscv64", limen_target))]
    Faulted(crate::basis::unit::ExecutionFault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Inspection {
    Live,
    Ending,
    Ended(ObservedEnd),
}

pub fn inspect_with_permit<'a>(
    units: &UnitPool,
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
                        #[cfg(all(target_arch = "riscv64", limen_target))]
                        End::Faulted(fault) => ObservedEnd::Faulted(fault),
                    }),
                },
            )
        },
    )
}

pub fn inspect_members_with_permit<'a>(
    units: &UnitPool,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    Selected,
    Ending,
    Ended,
}

pub(super) fn prior_stop(lifecycle: Lifecycle) -> Option<Stop> {
    match lifecycle {
        Lifecycle::Live => None,
        Lifecycle::Ending => Some(Stop::Ending),
        Lifecycle::Ended(_) => Some(Stop::Ended),
    }
}

/// Select the external Stop winner. A running stoppable entry must yield or
/// return before its original dispatch can actually leave. A Tick or deadline
/// already parked has its own cleanup owner; use its corresponding operation.
pub fn stop_with_permit<'a>(
    units: &UnitPool,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    with_permit(
        units,
        Some(room),
        source,
        UnitRights::STOP,
        mode,
        |unit, held| {
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("Unit and Room");
            if let Some(prior) = prior_stop(units.lifecycle(unit)?) {
                return Ok(prior);
            }
            let stoppable = units.live(unit)?.0.stoppable;
            if !stoppable && units.needs_resume(unit)? {
                return Err(Error::Busy);
            }
            room.begin_stop(unit, stoppable)?;
            units
                .begin_end(unit, End::Cancelled)
                .expect("validated live Unit");
            Ok(Stop::Selected)
        },
    )
}

/// Stop a qualified Kernel continuation parked on this exact Tick. The Tock
/// retains its first result and all of its finite-deadline cleanup obligations.
pub fn stop_tick_with_permit<'a, const N: usize>(
    units: &UnitPool,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    tick: &Tick<N, Occupancy>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    room.check_scope(units.scope)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 3 }>::new();
    let mut plan = work.plan();
    plan.insert(&units.state).expect("Unit");
    plan.insert(&room.state).expect("Room");
    plan.insert(&tick.state).expect("original Tick");
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, UnitRights::STOP)?;
        let state = held.access(&units.state).expect("Unit");
        if let Some(prior) = prior_stop(state.lifecycle(unit)?) {
            return Ok(prior);
        }
        if !state.live(unit)?.0.stoppable {
            return Err(Error::Unsupported);
        }
        let admission = held
            .access(&room.state)
            .expect("Room")
            .admission(unit)
            .ok_or(Error::Gone)?;
        super::tick::stop_wait_held(units, room, tick, unit, admission, held)?;
        Ok(Stop::Selected)
    })?
}

/// Cancel a direct pure deadline and select Stop in the same transition.
pub fn stop_deadline_with_permit<'a, const N: usize>(
    units: &UnitPool,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    sign: &Sign<'_, N, Occupancy>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    room.check_scope(units.scope)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 3 }>::new();
    let mut plan = work.plan();
    plan.insert(&units.state).expect("Unit");
    plan.insert(&room.state).expect("Room");
    plan.insert(&sign.deadlines).expect("original clock");
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, UnitRights::STOP)?;
        let state = held.access(&units.state).expect("Unit");
        if let Some(prior) = prior_stop(state.lifecycle(unit)?) {
            return Ok(prior);
        }
        if !state.live(unit)?.0.stoppable {
            return Err(Error::Unsupported);
        }
        let (room, deadlines) = held
            .access_pair(&room.state, &sign.deadlines)
            .expect("Room and Sign");
        let (occupancy, tock) = room.pure_wait(unit)?;
        if deadlines.observation(tock, occupancy) != Ok(None) {
            return Err(Error::Gone);
        }
        deadlines.withdraw(tock, occupancy).expect("exact deadline");
        room.release_pure_wait(occupancy, tock);
        held.access(&units.state)
            .expect("Unit")
            .begin_end(unit, End::Cancelled)
            .expect("validated live Unit");
        Ok(Stop::Selected)
    })?
}

/// Deliver an additional holding of the same branch to an exact Cage receiver.
pub fn share_permit_to_cage<'a>(
    units: &UnitPool,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    deliver(units, source, owner, receive, DeliveryMode::Share, mode)
}

/// Move the original holding to an exact Cage receiver. Any subsequent use of
/// the released source position must revalidate its old generation.
pub fn transfer_permit_to_cage<'a>(
    units: &UnitPool,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    deliver(units, source, owner, receive, DeliveryMode::Transfer, mode)
}

fn deliver<'a>(
    units: &UnitPool,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    delivery: DeliveryMode,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    let receiver = owner.delivery(receive)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 1 }>::new();
    let mut plan = work.plan();
    receiver.plan(&mut plan);
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let source = source.holding(held)?;
        if source.resolve(held)?.unit().scope() != units.scope {
            return Err(Error::Gone);
        }
        Ok(receiver.deliver(held, source, delivery)?)
    })?
}
