//! Joint entry, occupancy, and settlement of actual machine departure.

use crate::{
    basis::{
        nest::{Binding as NestBinding, NestRef},
        room::{IdleObservation, LeaveDestination, Occupancy, Room},
        unit::{End, KernelProfile},
    },
    metal::{
        processor::treaty::{self, DispatchSet, LocalExecution, ProcessorId, Terminal},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::ops::Range;

use super::{Error, UnitPool, check_dispatchers, current::Start, local, with_unit_room};

pub(super) fn dispatcher(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    check_dispatchers(room, dispatchers)?;
    let (id, local) = local(dispatchers.records)?;
    if !treaty::cooperative_ready() {
        return Err(Error::Unsupported);
    }
    if !treaty::can_switch() {
        return Err(Error::Protection);
    }
    if !local.on_dispatcher_stack() {
        return Err(if local.running().is_some() {
            Error::Busy
        } else {
            Error::Protection
        });
    }
    Ok((id, local))
}

/// Observe an attached dispatcher's empty compatible queue in ordinary execution.
/// The later hardware wait can check the observation without retaining a Turn.
/// The caller supplies valid wake coverage for subsequent Ready publications.
pub fn observe_idle(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<Option<IdleObservation>, Error> {
    let (processor, _) = dispatcher(room, dispatchers)?;
    room.state
        .acquire(|room| room.observe_idle(processor))?
        .map_err(Error::from)
}

/// Run one ready Unit until it yields or returns on its own stack.
/// The original admission remains occupied until `vacate`.
pub fn enter(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
) -> Result<Option<Occupancy>, Error> {
    let (id, local) = dispatcher(room, dispatchers)?;
    let Some((unit, nest)) = with_unit_room(units, room, |units, room| {
        let Some(unit) = room.candidate(id)? else {
            return Ok(None);
        };
        let (binding, _) = units.live(unit)?;
        Ok(Some((unit, binding.nest.as_ref().map(NestRef::binding))))
    })?
    else {
        return Ok(None);
    };
    let mut workspace = TurnWorkspace::<3>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    if let Some(nest) = nest {
        plan.insert(nest.state()).expect("original Nest owner");
    }
    let (occupancy, context, entry, segment) = plan.acquire(TurnMode::Slow, |held| {
        if let Some(nest) = nest {
            nest.check_current(held)?;
        }
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("original owners");
        if room.candidate(id)? != Some(unit) {
            return Err(Error::Busy);
        }
        let (binding, context) = units.live(unit)?;
        if binding.nest.as_ref().map(NestRef::id) != nest.map(NestBinding::id) {
            return Err(Error::State);
        }
        if unsafe { context.suspended() }
            || binding.extension.as_ref().is_some_and(|lease| {
                let supply = lease.supply();
                supply.recovery().is_some() || !supply.permits(id)
            })
        {
            return Err(Error::Unsupported);
        }
        let entry = binding.entry;
        Ok((
            room.occupy(id, unit)?,
            context,
            entry,
            binding.extension.is_some(),
        ))
    })??;
    let start = Start {
        units,
        room,
        dispatchers: dispatchers.records,
        terminal,
        entry,
        funded: None,
        segment,
    };
    // Room retains this exact occupancy until this processor completes the
    // leave. The initial continuation copies Start before it can suspend.
    unsafe { local.enter(occupancy, context, (&raw const start).cast()) };
    Ok(Some(occupancy))
}

/// Enter one fixed-local ordinary Unit with a recoverable native span.
/// An existing interrupted frame must qualify for this same processor
/// and span. The original dispatcher still settles the exact Leave.
///
/// # Safety
/// The dispatcher owns and has confirmed actual interrupt/stop coverage
/// before entry, and its receiver retains all native effects. The Unit
/// may be suspended at every reachable PC in this span without leaving
/// invalid borrows, guards or machine controls. The retained stack,
/// mapping and native profile stay valid until its final departure.
/// A native segment additionally requires its original exact supplied
/// recovery span. This operation does not certify timing bounds or admit a Fund.
pub unsafe fn enter_recoverable(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    span: Range<usize>,
) -> Result<Option<Occupancy>, Error> {
    unsafe { enter_with_stop(units, room, dispatchers, terminal, span, false) }
}

/// Run a fixed-local native segment whose original timer can end it.
/// After an accepted stop the original Unit leaves without a continuation.
///
/// # Safety
/// In addition to `enter_recoverable`, every dynamic execution in this
/// exact segment span permits abandoning the whole Unit stack. No part
/// of the entry or body may leave live external borrows, guards or any
/// other cleanup obligation pending there. Keep the original receiver
/// and the segment's full native image qualified until the leave.
pub unsafe fn enter_discardable_segment(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    span: Range<usize>,
) -> Result<Option<Occupancy>, Error> {
    unsafe { enter_with_stop(units, room, dispatchers, terminal, span, true) }
}

unsafe fn enter_with_stop(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    span: Range<usize>,
    discard: bool,
) -> Result<Option<Occupancy>, Error> {
    let (id, local) = dispatcher(room, dispatchers)?;
    if units.profile == KernelProfile::LocalNest || span.is_empty() {
        return Err(Error::Unsupported);
    }
    let Some((occupancy, context, entry, segment)) = with_unit_room(units, room, |units, room| {
        let Some(unit) = room.candidate(id)? else {
            return Ok(None);
        };
        let (binding, context) = units.live(unit)?;
        let segment = binding.extension.as_ref().map(|lease| lease.supply());
        if segment.is_some_and(|supply| supply.recovery() != Some((span.start, span.end)))
            || (discard && (segment.is_none() || unsafe { context.suspended() }))
            || binding.affinity != Some(id)
            || !unsafe { local.permits_recovery(context, &span) }
        {
            return Err(Error::Unsupported);
        }
        Ok(Some((
            room.occupy_recoverable(id, unit)?,
            context,
            binding.entry,
            segment.is_some(),
        )))
    })?
    else {
        return Ok(None);
    };
    let start = Start {
        units,
        room,
        dispatchers: dispatchers.records,
        terminal,
        entry,
        funded: None,
        segment,
    };
    unsafe {
        if discard {
            local.enter_discardable(occupancy, context, (&raw const start).cast(), span);
        } else {
            local.enter_recoverable(occupancy, context, (&raw const start).cast(), span);
        }
    }
    Ok(Some(occupancy))
}

pub fn vacate(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
) -> Result<(), Error> {
    check_dispatchers(room, dispatchers)?;
    room.check_scope(occupancy.unit().scope())?;
    let (_, local) = local(dispatchers.records)?;
    if let Some(receipt) = local
        .stopped()
        .filter(|receipt| receipt.occupancy() == occupancy && receipt.discarded())
    {
        return with_unit_room(units, room, |units, room| {
            room.check_unfunded(occupancy)?;
            units.live(occupancy.unit())?;
            // The terminal machine return has already left the discarded
            // stack. In the same Turn, close the Unit and its original
            // admission so there is no later entry to that continuation.
            room.request_leave(occupancy, LeaveDestination::Release)?;
            units
                .begin_end(occupancy.unit(), End::Cancelled)
                .expect("original live Unit");
            room.vacate(receipt).expect("original terminal departure");
            local.settle(receipt);
            Ok(())
        });
    }
    room.state.acquire(|room| {
        room.check_unfunded(occupancy)?;
        let receipt = local
            .stopped()
            .filter(|receipt| receipt.occupancy() == occupancy)
            .ok_or(Error::Busy)?;
        if receipt.suspended() {
            room.request_leave(occupancy, LeaveDestination::Ready)?;
        }
        room.vacate(receipt)?;
        local.settle(receipt);
        Ok(())
    })?
}
