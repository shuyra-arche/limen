//! Unit service operations authorized by the original installed Pend.
use super::{Error, UnitPool, admission::submit_held};
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        pend::{self, DeliveryMode, HoldingAccess},
        room::{AdmissionId, FundId, FundedStack, LeaveDestination, Occupancy, Room},
        sign::Sign,
        unit::{End, Lifecycle, MemberPage, Queue, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        HoldingSource,
        cage::SourceError,
        holding::{Admission, CAGE_HOLDING_TURNS},
    },
    metal::{
        processor::treaty::DispatchSet,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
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
            if !stoppable && units.has_continuation(unit)? {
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

/// Stop the exact registered suspension from its original dispatcher. The
/// machine may still hold the Leave, or Room may already have settled it.
/// A cooperative Yield, Wait or a subsequent capture cannot qualify.
///
/// # Safety
/// The caller proves that this specific interrupted stack can now be retired:
/// every outstanding destructor and linear obligation is settled or has an
/// independent owner, and no outstanding borrow or native effect requires
/// its storage. A range appointed only for suspension does not prove this.
pub unsafe fn stop_preempted_with_permit<'a>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    original: Occupancy,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    super::check_dispatchers(room, dispatchers)?;
    let (processor, local) = dispatchers.resident_dispatcher()?;
    if original.processor() != processor.get() {
        return Err(Error::Gone);
    }
    with_permit(
        units,
        Some(room),
        source,
        UnitRights::STOP,
        mode,
        |unit, held| {
            if unit != original.unit() {
                return Err(Error::Gone);
            }
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("original Unit and Room");
            if let Some(prior) = prior_stop(units.lifecycle(unit)?) {
                return Ok(prior);
            }
            let (binding, context) = units.live(unit)?;
            if binding.queue != Queue::Ordinary
                || binding.span.is_none()
                || binding.affinity != Some(processor)
            {
                return Err(Error::Unsupported);
            }
            if let Some(leave) = local
                .stopped()
                .filter(|leave| leave.occupancy() == original)
            {
                room.check_unfunded(original)?;
                if !leave.suspended() {
                    return Err(Error::Busy);
                }
                room.request_leave(original, LeaveDestination::Release)?;
                room.vacate(leave).expect("validated native departure");
                local.settle(leave);
            } else {
                room.check_ready_after(original)?;
                // The exact Ready under this Turn excludes every machine writer.
                if !unsafe { context.suspended() } {
                    return Err(Error::Busy);
                }
                room.cancel_ready(unit).expect("validated successor Ready");
            }
            units
                .begin_end(unit, End::Cancelled)
                .expect("validated live Unit");
            Ok(Stop::Selected)
        },
    )
}

/// Permission from the native stack owner to retire one exact funded continuation.
/// The STOP holding and the settled Room and dispatcher are checked separately.
pub struct FundedStackRelease {
    original: Occupancy,
    stack: FundedStack,
}

impl FundedStackRelease {
    /// A returned unused charge can leave a new stack wholly unentered.
    pub fn unentered(original: Occupancy) -> Self {
        Self {
            original,
            stack: FundedStack::Unentered,
        }
    }

    /// # Safety
    /// If this dispatch left an interrupted stack, its owner must prove that
    /// all suspended borrows, destructors, extension and native effects can be
    /// released or have independent owners. An approved IRQ span permits resume only.
    pub unsafe fn interrupted(original: Occupancy) -> Self {
        Self {
            original,
            stack: FundedStack::Interrupted,
        }
    }

    /// # Safety
    /// If this dispatch left a cooperative deadline continuation, its owner
    /// must prove that discarding its pending result (including Capacity) and
    /// the caller's frames requires no further cleanup or use of their storage.
    pub unsafe fn deadline(original: Occupancy) -> Self {
        Self {
            original,
            stack: FundedStack::Deadline,
        }
    }
}

/// Cancel a settled Ready of a closing Fund on its original dispatcher.
/// An armed deadline must first be serviced by its Sign. No new charge is
/// needed. The ordinary Ending and reap path retains custody of the stack.
pub fn stop_funded_ready_with_permit<'a>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    release: FundedStackRelease,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    super::check_dispatchers(room, dispatchers)?;
    let (processor, local) = dispatchers.resident_dispatcher()?;
    let original = release.original;
    if original.processor() != processor.get() {
        return Err(Error::Gone);
    }
    with_permit(
        units,
        Some(room),
        source,
        UnitRights::STOP,
        mode,
        |unit, held| {
            if unit != original.unit() {
                return Err(Error::Gone);
            }
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("Unit and Room");
            let (binding, context) = units.live(unit)?;
            if binding.queue != Queue::Funded(fund) || binding.affinity != Some(processor) {
                return Err(Error::Gone);
            }
            let stack = room.retiring_stack(processor, fund, original)?;
            if stack != release.stack
                || local.running().is_some()
                || local.stopped().is_some()
                || !local.accounting().idle()
            {
                return Err(Error::Busy);
            }
            // The successor Ready under this Turn excludes all machine writes.
            if unsafe { context.suspended() } != (stack == FundedStack::Interrupted) {
                return Err(Error::State);
            }
            room.cancel_ready(unit).expect("validated successor Ready");
            units
                .begin_end(unit, End::Cancelled)
                .expect("validated live Unit");
            Ok(Stop::Selected)
        },
    )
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
