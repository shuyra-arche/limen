//! Joint entry and actual native occupation of a Room opportunity.

use crate::cross::continuation::{UnitPool, check_dispatchers, current::FundEntry, with_unit_room};
use crate::cross::custody::internal::Binding;
use crate::{
    basis::{
        room::{Occupancy, Room},
        unit::{KernelProfile, UnitId},
    },
    metal::{
        processor::treaty::{DispatchSet, LocalExecution, ProcessorId, Terminal, TimerRecovery},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
use core::ops::Range;

use super::Error;
#[cfg(limen_target)]
use super::charge::entry::end;
#[cfg(limen_target)]
use crate::cross::continuation::{Current, local};
use crate::metal::processor::treaty::Dispatcher;

pub(in crate::cross) fn dispatcher(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    check_dispatchers(room, dispatchers)?;
    Ok(dispatchers.current_dispatcher()?)
}

/// Run one ready Unit until it yields, returns or a scheduling tick
/// suspends it inside its appointed `create_preemptible` span.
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
    let prepared = with_unit_room(units, room, |units, room| {
        let Some(candidate) = room.nominate(id)? else {
            return Ok::<_, Error>(None);
        };
        let (binding, _) = units.live(candidate.unit())?;
        if binding.affinity.paired() {
            // Only a PeerDispatch retains K until the original Leave settles.
            return Err(Error::Unsupported);
        }
        Ok(Some((candidate, binding.memory.native())))
    })?;
    let Some((candidate, memory)) = prepared else {
        return Ok(None);
    };
    let unit = candidate.unit();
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
        room.check_candidate_ready(candidate)?;
        let (binding, context) = units.live(unit)?;
        if binding.memory.context() != memory.map(Binding::context)
            || binding.memory.native().map(|origin| origin.original.id)
                != memory.map(|origin| origin.original.id)
        {
            return Err(Error::State);
        }
        let span = binding.span.map(|(start, end)| start..end);
        if let Some(span) = &span {
            // Only create_preemptible appoints a span on the ordinary queue.
            // Its binding survives yield, interception and redispatch.
            if !binding.affinity.fixed(id)
                || !crate::metal::processor::treaty::stop_ready()
                || !unsafe { local.permits_recovery(context, span) }
            {
                return Err(Error::Unsupported);
            }
        } else if unsafe { context.suspended() } {
            return Err(Error::Unsupported);
        }
        if binding.extension.as_ref().is_some_and(|lease| {
            let supply = lease.supply();
            supply.recovery().is_some() || !supply.permits(id)
        }) {
            return Err(Error::Unsupported);
        }
        let entry = binding.entry;
        Ok((
            room.occupy_candidate(candidate, span.is_some())?,
            context,
            entry,
            binding.extension.is_some(),
            binding.stoppable,
            span,
        ))
    };
    let (occupancy, context, entry, segment, stoppable, span) = match (memory, native) {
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
    let argument = (&raw const start).cast();
    unsafe {
        match span {
            Some(span) => local.enter_recoverable(
                occupancy,
                native,
                TimerRecovery::SchedulingTick(context),
                argument,
                span,
            ),
            None => local.enter(occupancy, native, context, argument),
        }
    };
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
    let mut workspace =
        TurnWorkspace::<{ 4 + crate::cross::founding::UNIT_PROJECTION_TURNS }>::new();
    let mut pins = [const { None }; crate::cross::founding::UNIT_PROJECTION_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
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
        let Some(candidate) = room.nominate(id)? else {
            return Ok(None);
        };
        let (binding, context) = units.live(candidate.unit())?;
        let segment = binding.extension.as_ref().map(|lease| lease.supply());
        if binding.stoppable
            || binding.span.is_some()
            || segment.is_some_and(|supply| supply.recovery() != Some((span.start, span.end)))
            || (discard && (segment.is_none() || unsafe { context.suspended() }))
            || !binding.affinity.fixed(id)
            || !unsafe { local.permits_recovery(context, &span) }
        {
            return Err(Error::Unsupported);
        }
        Ok(Some((
            room.occupy_candidate(candidate, true)?,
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
        stoppable: false,
        segment,
    };
    unsafe {
        if discard {
            local.enter_discardable(occupancy, context, (&raw const start).cast(), span);
        } else {
            local.enter_recoverable(
                occupancy,
                None,
                TimerRecovery::Targeted(context),
                (&raw const start).cast(),
                span,
            );
        }
    }
    Ok(Some(occupancy))
}

#[cfg_attr(
    not(limen_target),
    expect(
        dead_code,
        reason = "the native first-entry trampoline consumes this exact dispatch record"
    )
)]
pub(in crate::cross) struct Start {
    pub(in crate::cross) terminal: Terminal,
    pub(in crate::cross) units: &'static UnitPool,
    pub(in crate::cross) room: &'static Room,
    pub(in crate::cross) dispatchers: &'static [Dispatcher<Occupancy>],
    pub(in crate::cross) entry: crate::cross::continuation::ExecutionEntry,
    pub(in crate::cross) funded: Option<FundEntry>,
    pub(in crate::cross) segment: bool,
    pub(in crate::cross) stoppable: bool,
}

#[cfg(limen_target)]
pub(in crate::cross) extern "C" fn start(argument: *const ()) -> ! {
    // On first entry this points to the suspended dispatcher's live Start.
    let start = unsafe { argument.cast::<Start>().read() };
    let (_, local) = local(start.dispatchers).expect("attached processor");
    let unit = local.running().expect("authorized Kernel Unit").unit();
    let mut current = Current::entered(
        start.units,
        start.room,
        start.dispatchers,
        unit,
        start.stoppable,
        start.funded,
        start.segment.then_some(start.terminal),
    );
    if let Err(error) = current.admit_resumed() {
        start.terminal.reject(format_args!(
            "FAIL Limen execution: initial entry {error:?}\n"
        ));
    }
    let result = match start.entry {
        crate::cross::continuation::ExecutionEntry::Kernel(entry) => {
            let value = entry(&mut current);
            if start.funded.is_some() {
                end(&current, start.terminal, value);
            }
            crate::basis::unit::End::Returned { value }
        }
        #[cfg(limen_target)]
        crate::cross::continuation::ExecutionEntry::FundedPeer(entry) => {
            if start.funded.is_none() {
                start
                    .terminal
                    .reject(format_args!("FAIL unqualified Funded Peer"));
            }
            use crate::cross::continuation::FundedPeerBody;
            match entry.body {
                FundedPeerBody::Kernel(body) => super::charge::entry::end_peer(
                    &current,
                    start.terminal,
                    crate::metal::processor::treaty::MeterExit::Returned(body()),
                ),
                FundedPeerBody::User(image) => {
                    let result =
                        crate::cross::continuation::user::run(&mut current, *image, start.terminal);
                    super::charge::entry::end_user(&current, start.terminal, result, true)
                }
            }
        }
        crate::cross::continuation::ExecutionEntry::User8004(image) => {
            let result = crate::cross::continuation::user::run(&mut current, image, start.terminal);
            if start.funded.is_some() {
                super::charge::entry::end_user(&current, start.terminal, result, false);
            }
            result
        }
    };
    if let Err(error) = current.leave_end(Some(result)) {
        start.terminal.reject(format_args!(
            "FAIL Limen execution: terminal leave {error:?}\n"
        ));
    }
    start.terminal.reject(format_args!(
        "FAIL Limen execution: terminal continuation resumed\n"
    ))
}
