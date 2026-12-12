//! Native Room admission and exact cancellation of an executing Unit.

use crate::cross::continuation::with_unit_room;
use crate::cross::continuation::{UnitPool, check_dispatchers};
use crate::cross::holding::{
    SourceError,
    unit::{AuthorizationError, with_permit},
};
use core::ops::Range;
use {
    crate::{
        basis::{
            room::{self, Class, FundId, FundedStack, LeaveDestination, Occupancy, Room},
            unit::{self, End, Lifecycle, UnitPermit, UnitRights},
        },
        cross::holding::HoldingSource,
        utils::sync::treaty::{TurnAcquireError, TurnMode},
    },
    metal::processor::treaty::{DispatchError, DispatchSet},
};

/// A stop request did not qualify for the original Unit or native departure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Source(SourceError),
    Denied,
    Busy,
    Gone,
    State,
    Unsupported,
    Occupancy(super::Error),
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

impl From<super::Error> for Error {
    fn from(error: super::Error) -> Self {
        match error {
            super::Error::Busy => Self::Busy,
            super::Error::Gone => Self::Gone,
            super::Error::State => Self::State,
            super::Error::Unsupported => Self::Unsupported,
            other => Self::Occupancy(other),
        }
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        super::Error::from(error).into()
    }
}

impl From<DispatchError> for Error {
    fn from(error: DispatchError) -> Self {
        super::Error::from(error).into()
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        super::Error::from(error).into()
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        super::Error::from(error).into()
    }
}

impl From<crate::cross::continuation::Error> for Error {
    fn from(error: crate::cross::continuation::Error) -> Self {
        super::Error::from(error).into()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    Selected,
    Ending,
    Ended,
}

pub(in crate::cross) fn prior_stop(lifecycle: Lifecycle) -> Option<Stop> {
    match lifecycle {
        Lifecycle::Living => None,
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
    check_dispatchers(room, dispatchers)?;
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
                || !binding.affinity.fixed(processor)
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
    check_dispatchers(room, dispatchers)?;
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
            if binding.class != Class::Funded(fund) || !binding.affinity.fixed(processor) {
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

impl crate::cross::continuation::Current {
    /// Allow an accepted local stop interrupt to stop this dispatch while
    /// executing in the half-open native instruction span. A native return
    /// outside the span preserves the current Unit; the caller still owns
    /// ordinary progress and any unsettled timer effects.
    ///
    /// # Safety
    /// Every execution at these resident instruction addresses during the
    /// original occupancy must allow abandoning its whole Unit stack without
    /// leaving guards, live external borrows or owed cleanup. The original
    /// installed handler, native execution profile and processor-local
    /// controls must remain valid while the permission is live. The native
    /// unmask must order this publication before an IRQ can be delivered, for
    /// example by using an assembly unmask with a compiler memory clobber.
    /// A switch or terminal return closes this permission.
    pub unsafe fn allow_stop_in(&mut self, span: Range<usize>) -> Result<Occupancy, super::Error> {
        if self.is_funded() {
            return Err(super::Error::Unsupported);
        }
        let running = self.running()?;
        running.check_wait()?;
        // The integer-only stop contract cannot abandon a native segment.
        if self.has_segment() {
            return Err(super::Error::Unsupported);
        }
        with_unit_room(self.units, self.room, |units, room| {
            let (binding, _) = units.live(self.id())?;
            if binding.stoppable || binding.affinity.paired() {
                return Err(super::Error::Unsupported);
            }
            Ok(room.check_occupied(running.occupancy)?)
        })?;
        running
            .local
            .allow_stop_in(span)
            .then_some(running.occupancy)
            .ok_or(super::Error::State)
    }
}
