//! Joint entry and actual native occupation of a Room opportunity.

use crate::cross::continuation::{
    ExecutionEntry, KernelBinding, UnitPool, check_dispatchers, current::FundEntry, with_unit_room,
};
use crate::cross::custody::internal::Binding;
use core::ops::Range;
use {
    crate::{
        basis::{
            room::{Occupancy, Room},
            unit::{KernelProfile, UnitId},
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
    metal::processor::treaty::{
        Continuation, DispatchSet, Dispatcher, LocalExecution, ProcessorId, Terminal, TimerRecovery,
    },
};

use super::Error;
use super::charge::entry::end;
use crate::cross::continuation::{Current, local};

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
    enter_local(units, room, dispatchers, terminal, |_| None)
}

/// Keep the original result (including the exact occupied Room position)
/// private until the switch is acknowledged. Metal can settle an outstanding
/// write from readback or reapply its original pair. A second unknown
/// observation, or a different rejection, requires the trusted terminal.
fn confirm<T>(
    retained: T,
    mut switch: impl FnMut() -> Result<(), crate::basis::nest::Error>,
) -> Result<T, (T, crate::basis::nest::Error)> {
    use crate::basis::nest::Error::Switch;
    use metal::memory::mmu::treaty::SwitchError::Unconfirmed;
    match switch() {
        Ok(()) => Ok(retained),
        Err(Switch(Unconfirmed)) => match switch() {
            Ok(()) => Ok(retained),
            Err(error) => Err((retained, error)),
        },
        Err(error) => Err((retained, error)),
    }
}

use crate::cross::custody::internal::Custody;
pub(crate) fn enter_local<'a>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    resolve: impl FnOnce(Binding) -> Option<&'a mut Custody<'static, 'static>>,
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
    // The nomination alone grants no execution. Resume only the exact
    // retained owner, then revalidate the candidate and real controls
    // under the original joint Turn before occupation.
    let mut target = memory.and_then(resolve);
    if let Some(owner) = target.as_deref_mut() {
        let origin = memory.ok_or(Error::State)?;
        if !local.on_dispatcher_stack()
            || owner.context() != origin.context()
            || owner.execution_binding().original.id != origin.original.id
            || origin.native()?.processor() != id.get()
        {
            return Err(Error::Protection);
        }
        if let Err((_, error)) = confirm((), || unsafe { owner.resume_local() }) {
            terminal.reject(format_args!("FAIL resume {unit:?} {error:?}\n"));
        }
    }
    let result = (|| {
        let native = memory.map(Binding::native).transpose()?;
        if native.is_some() && !metal::processor::treaty::cooperative_ready_in(native) {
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
                    || !metal::processor::treaty::stop_ready()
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
            let entry = OrdinaryEntry::capture(binding, context);
            let occupancy = room.occupy_candidate(candidate, span.is_some())?;
            Ok((occupancy, entry, span))
        };
        let (occupancy, entry, span) = match (memory, native) {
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
        let (context, start) = entry.start(units, room, dispatchers, terminal);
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
    })();
    let Some(owner) = target else {
        return result;
    };
    match confirm(result, || unsafe { owner.pause_local() }) {
        Ok(confirmed) => confirmed,
        Err((_held, error)) => terminal.reject(format_args!("FAIL restore {unit:?} {error:?}\n")),
    }
}

#[cfg(test)]
#[path = "../../../tests/cross/occupancy/entry.rs"]
mod tests;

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
        views.refresh_for_unit(binding.logical, held, unit)?;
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
    unsafe { enter_with_stop(units, room, dispatchers, terminal, span, Stop::Recoverable) }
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
    unsafe {
        enter_with_stop(
            units,
            room,
            dispatchers,
            terminal,
            span,
            Stop::DiscardableSegment,
        )
    }
}

enum Stop {
    Recoverable,
    DiscardableSegment,
}

unsafe fn enter_with_stop(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    span: Range<usize>,
    stop: Stop,
) -> Result<Option<Occupancy>, Error> {
    let (id, local) = dispatcher(room, dispatchers)?;
    if units.profile == KernelProfile::Context || span.is_empty() {
        return Err(Error::Unsupported);
    }
    let Some((occupancy, entry)) = with_unit_room(units, room, |units, room| {
        let Some(candidate) = room.nominate(id)? else {
            return Ok(None);
        };
        let (binding, context) = units.live(candidate.unit())?;
        let segment = binding.extension.as_ref().map(|lease| lease.supply());
        if binding.stoppable
            || binding.span.is_some()
            || segment.is_some_and(|supply| supply.recovery() != Some((span.start, span.end)))
            || (matches!(stop, Stop::DiscardableSegment)
                && (segment.is_none() || unsafe { context.suspended() }))
            || !binding.affinity.fixed(id)
            || !unsafe { local.permits_recovery(context, &span) }
        {
            return Err(Error::Unsupported);
        }
        let entry = OrdinaryEntry::capture(binding, context);
        let occupancy = room.occupy_candidate(candidate, true)?;
        Ok(Some((occupancy, entry)))
    })?
    else {
        return Ok(None);
    };
    let (context, start) = entry.start(units, room, dispatchers, terminal);
    let argument = (&raw const start).cast();
    unsafe {
        match stop {
            Stop::DiscardableSegment => local.enter_discardable(occupancy, context, argument, span),
            Stop::Recoverable => local.enter_recoverable(
                occupancy,
                None,
                TimerRecovery::Targeted(context),
                argument,
                span,
            ),
        }
    }
    Ok(Some(occupancy))
}

/// The original continuation and its ordinary entry properties leave the
/// Unit Turn together. The dispatcher retains the separate Room occupancy.
pub(super) struct OrdinaryEntry {
    context: &'static Continuation,
    entry: ExecutionEntry,
    segment: bool,
    stoppable: bool,
}

impl OrdinaryEntry {
    pub(super) fn capture(binding: &KernelBinding, context: &'static Continuation) -> Self {
        Self {
            context,
            entry: binding.entry,
            segment: binding.extension.is_some(),
            stoppable: binding.stoppable,
        }
    }

    pub(super) fn start(
        self,
        units: &'static UnitPool,
        room: &'static Room,
        dispatchers: &DispatchSet<Occupancy>,
        terminal: Terminal,
    ) -> (&'static Continuation, Start) {
        let start = Start {
            units,
            room,
            dispatchers: dispatchers.records(),
            terminal,
            entry: self.entry,
            funded: None,
            segment: self.segment,
            stoppable: self.stoppable,
        };
        (self.context, start)
    }
}

pub(super) struct Start {
    pub(super) terminal: Terminal,
    pub(super) units: &'static UnitPool,
    pub(super) room: &'static Room,
    pub(super) dispatchers: &'static [Dispatcher<Occupancy>],
    pub(super) entry: ExecutionEntry,
    pub(super) funded: Option<FundEntry>,
    pub(super) segment: bool,
    pub(super) stoppable: bool,
}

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
        ExecutionEntry::Kernel(entry) => {
            let value = entry(&mut current);
            if start.funded.is_some() {
                end(&current, start.terminal, value);
            }
            crate::basis::unit::End::Returned { value }
        }
        ExecutionEntry::FundedPeer(entry) => {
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
                    metal::processor::treaty::MeterExit::Returned(body()),
                ),
                FundedPeerBody::User(image) => {
                    let result = crate::cross::continuation::user::run(
                        &mut current,
                        crate::cross::continuation::UserProgram {
                            image: *image,
                            route: None,
                            initial: None,
                        },
                        start.terminal,
                    );
                    super::charge::entry::end_user(&current, start.terminal, result, true)
                }
            }
        }
        ExecutionEntry::User8004(program) => {
            let result =
                crate::cross::continuation::user::run(&mut current, program, start.terminal);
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
