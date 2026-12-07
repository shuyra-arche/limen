//! Native Room admission and exact cancellation of an executing Unit.

use super::{Error, UnitPool};
use crate::cross::holding::unit::{authorize, with_permit};
use crate::{
    basis::{
        pend::HOLDING_PINS,
        room::{Class, FundId, FundedStack, LeaveDestination, Occupancy, Room},
        sign::Sign,
        unit::{End, Lifecycle, UnitPermit, UnitRights},
    },
    cross::{HoldingSource, holding::CAGE_HOLDING_TURNS},
    metal::{
        processor::treaty::DispatchSet,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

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
            if binding.class != Class::Ordinary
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
            if binding.class != Class::Funded(fund) || binding.affinity != Some(processor) {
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
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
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
