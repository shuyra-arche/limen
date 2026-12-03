//! Joint entry, occupancy, and settlement of actual machine departure.

use crate::cross::mapping::internal::Binding;
use crate::{
    basis::{
        room::{LeaveDestination, Occupancy, Room},
        unit::{End, KernelProfile, UnitId},
    },
    metal::{
        processor::treaty::{DispatchSet, LocalExecution, ProcessorId, Terminal},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
use core::ops::Range;

use super::{Error, UnitPool, check_dispatchers, current::Start, local, with_unit_room};

pub(super) fn dispatcher(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    check_dispatchers(room, dispatchers)?;
    Ok(dispatchers.current_dispatcher()?)
}

/// Run one ready Unit until it yields or returns on its own stack.
/// The original admission remains occupied until `vacate`.
pub fn enter(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
) -> Result<Option<Occupancy>, Error> {
    let (id, local) = if units.profile == KernelProfile::Context {
        check_dispatchers(room, dispatchers)?;
        dispatchers.resident_dispatcher()?
    } else {
        dispatcher(room, dispatchers)?
    };
    let candidate = with_unit_room(units, room, |units, room| {
        let Some(unit) = room.candidate(id)? else {
            return Ok(None);
        };
        let (binding, _) = units.live(unit)?;
        Ok(Some((unit, binding.memory.native())))
    })?;
    let Some((unit, memory)) = candidate else {
        return Ok(None);
    };
    let native = memory.map(Binding::native).transpose()?;
    if native.is_some() && !crate::metal::processor::treaty::cooperative_ready_in(native) {
        return Err(Error::Unsupported);
    }
    let occupy = |held: &mut TurnAccess<'_>| {
        if let Some(origin) = memory {
            if Some(origin.check_execution(held)?) != native {
                return Err(Error::Busy);
            }
        }
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("original owners");
        if room.candidate(id)? != Some(unit) {
            return Err(Error::Busy);
        }
        let (binding, context) = units.live(unit)?;
        if binding.memory.context() != memory.map(Binding::context)
            || binding.memory.native().map(|origin| origin.original.id)
                != memory.map(|origin| origin.original.id)
        {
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
            binding.stoppable,
        ))
    };
    let (occupancy, context, entry, segment, stoppable) = match (memory, native) {
        (Some(binding), Some(native)) if native.root().is_none() => {
            occupy_fixed(units, room, binding, unit, occupy)?
        }
        _ => {
            let mut workspace = TurnWorkspace::<5>::new();
            let mut plan = workspace.plan();
            plan.insert(&units.state).expect("Unit owner");
            plan.insert(&room.state).expect("Room owner");
            if let Some(nest) = memory {
                nest.plan(&mut plan)?;
            }
            plan.acquire(TurnMode::Slow, occupy)??
        }
    };
    let start = Start {
        native,
        units,
        room,
        dispatchers: dispatchers.records,
        terminal,
        entry,
        funded: None,
        stoppable,
        segment,
    };
    // Room retains this exact occupancy until this processor completes the
    // leave. The initial continuation copies Start before it can suspend.
    unsafe { local.enter(occupancy, context, (&raw const start).cast()) };
    Ok(Some(occupancy))
}

// Keep the bounded projection plan off the ordinary dispatcher's stack.
#[inline(never)]
fn occupy_fixed<R>(
    units: &UnitPool,
    room: &Room,
    binding: Binding,
    unit: UnitId,
    occupy: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    let views = binding.logical.unit_views(binding.qualification())?;
    let mut workspace = TurnWorkspace::<{ 4 + super::admission::UNIT_PROJECTION_TURNS }>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    binding.plan(&mut plan)?;
    views.plan(&mut plan)?;
    plan.acquire(TurnMode::Slow, |held| {
        views.validate(binding.logical, held, unit)?;
        occupy(held)
    })?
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
    if units.profile == KernelProfile::Context || span.is_empty() {
        return Err(Error::Unsupported);
    }
    let Some((occupancy, context, entry, segment)) = with_unit_room(units, room, |units, room| {
        let Some(unit) = room.candidate(id)? else {
            return Ok(None);
        };
        let (binding, context) = units.live(unit)?;
        let segment = binding.extension.as_ref().map(|lease| lease.supply());
        if binding.stoppable
            || segment.is_some_and(|supply| supply.recovery() != Some((span.start, span.end)))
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
        native: None,
        units,
        room,
        dispatchers: dispatchers.records,
        terminal,
        entry,
        funded: None,
        stoppable: false,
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
        #[cfg(target_arch = "riscv64")]
        if receipt.page_fault().is_some() {
            return Err(Error::Busy);
        }
        if receipt.suspended() {
            room.request_leave(occupancy, LeaveDestination::Ready)?;
        }
        room.vacate(receipt)?;
        local.settle(receipt);
        Ok(())
    })?
}

/// Close the original stopped Unit after a terminal page-fault decision.
#[cfg(target_arch = "riscv64")]
pub fn end_page_fault(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
) -> Result<(), Error> {
    check_dispatchers(room, dispatchers)?;
    room.check_scope(occupancy.unit().scope())?;
    let (_, local) = dispatchers.resident_dispatcher()?;
    let receipt = local
        .stopped()
        .filter(|r| r.occupancy() == occupancy)
        .ok_or(Error::Gone)?;
    let report = receipt.page_fault().ok_or(Error::State)?;
    let origin = units.state.acquire(|u| {
        let (binding, _) = u.live(occupancy.unit())?;
        Ok::<_, Error>(
            binding.fault.zip(
                binding
                    .memory
                    .reference()
                    .map(|reference| reference.binding()),
            ),
        )
    })??;
    let mut space = TurnWorkspace::<4>::new();
    let mut plan = space.plan();
    plan.insert(&room.state).expect("Room");
    plan.insert(&units.state).expect("Unit");
    if let Some((slot, binding)) = origin {
        plan.insert(&slot.0).expect("original fault");
        plan.insert(binding.state()).expect("original Nest");
    }
    plan.acquire(TurnMode::Slow, |held| {
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("Room and Unit");
        room.check_unfunded(occupancy)?;
        let (b, _) = units.live(occupancy.unit())?;
        if b.fault.map(core::ptr::from_ref) != origin.map(|(slot, _)| core::ptr::from_ref(slot)) {
            return Err(Error::Gone);
        }
        room.request_leave(occupancy, LeaveDestination::Release)?;
        units
            .begin_end(occupancy.unit(), End::Faulted(report))
            .expect("original stopped Unit");
        room.vacate(receipt).expect("original fault departure");
        if let Some((slot, binding)) = origin
            && let Some(notice) = held
                .access(&slot.0)
                .expect("fault")
                .and_then(|s| s.step.notice())
        {
            binding
                .owner()
                .close_fault_attempt(notice.attempt.request, held);
        }
        local.settle(receipt);
        Ok(())
    })?
}
