//! Program coverage and enter the exact paid Occupancy.
use super::{FundError, Reason as Error, dispatcher, settlement::vacate_funded};
use crate::cross::continuation::{UnitPool, current::FundEntry};
use crate::{
    basis::{
        room::{Class, FundId, Occupancy, Room},
        sign::Sign,
    },
    cross::{
        custody::internal::Binding, occupancy::entry::Start, park::DeadlineProgress,
        park::deadline::service_funded_deadlines,
    },
    metal::{
        chrono::treaty::Deadline,
        memory::mmu::treaty::Context as NativeContext,
        processor::treaty::{Continuation, DispatchSet, LocalExecution, Terminal, TimerRecovery},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
#[cfg(limen_target)]
use crate::{
    cross::continuation::Current,
    metal::processor::treaty::{self, MeterExit},
};
use core::{num::NonZeroUsize, ops::Range};

#[cfg(limen_target)]
pub(in crate::cross) fn end(current: &Current, terminal: Terminal, value: u64) -> ! {
    let Ok(running) = current.running() else {
        terminal.reject(format_args!("FAIL Fund terminal gate"));
    };
    let Some(native) = running
        .local
        .accounting()
        .qualification()
        .map(|fund| fund.native)
    else {
        terminal.reject(format_args!("FAIL Fund terminal source"));
    };
    if !treaty::stop_ready_in(native) || !treaty::can_switch() {
        terminal.reject(format_args!("FAIL Fund terminal gate"));
    }
    let Some(context) = running
        .local
        .record_metered_exit(running.occupancy, MeterExit::Returned(value))
    else {
        terminal.reject(format_args!("FAIL Fund terminal occupation"));
    };
    unsafe { running.local.leave(running.occupancy, context) };
    terminal.reject(format_args!("FAIL Fund terminal continuation resumed"));
}

/// Confirm coverage of the original stop bound before opening the Meter.
/// The actual setting can be an earlier comparison owned by the same Timer.
pub fn enter_funded<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<Option<Occupancy>, FundError> {
    let Some((local, prepared)) = prepare_funded(units, room, dispatchers, terminal, fund, sign)?
    else {
        return Ok(None);
    };
    match prepared.enter(&local) {
        EntryOutcome::Measured(occupancy) => Ok(Some(occupancy)),
        EntryOutcome::Unused(occupancy) => {
            // An unsettled timer effect retains the original unused receipts
            // for a later Vacate. No other occupation may consume them.
            vacate_funded(units, room, dispatchers, fund, occupancy)?;
            Err(Error::Timing.into())
        }
    }
}

/// Local material after the original Charge and Meter arm together. This
/// never grants entry authority and never leaves the resident dispatcher.
struct Prepared {
    occupancy: Occupancy,
    context: &'static Continuation,
    start: Start,
    span: Range<usize>,
    native: Option<NativeContext>,
    opens: Deadline<'static>,
    planned: Deadline<'static>,
}

enum EntryOutcome {
    Measured(Occupancy),
    Unused(Occupancy),
}

fn prepare_funded<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<Option<(LocalExecution<'static, Occupancy>, Prepared)>, FundError> {
    room.check_scope(units.scope).map_err(Error::from)?;
    let (processor, local) = dispatcher(room, dispatchers, fund)?;
    if !local.accounting().idle() {
        return Err(Error::Busy.into());
    }
    match service_funded_deadlines(room, dispatchers, fund, sign, NonZeroUsize::MIN)? {
        DeadlineProgress::Armed | DeadlineProgress::Idle => {}
        DeadlineProgress::Recheck | DeadlineProgress::AwaitInterrupt => {
            return Err(Error::Busy.into());
        }
    }
    let Some((candidate, period, ceiling, (opens, shuts), closes)) = room
        .state
        .acquire(|room| {
            let configuration = room.fund(processor, fund)?;
            let ceiling = configuration.schedule.ceiling;
            let Some((candidate, period)) = room.funded_candidate(processor, fund, ceiling)? else {
                return Ok::<_, crate::basis::room::Error>(None);
            };
            let window = configuration
                .schedule
                .window(fund, period)
                .ok_or(crate::basis::room::Error::Gone)?;
            Ok(Some((
                candidate,
                period,
                ceiling,
                window,
                configuration.schedule.closes(),
            )))
        })
        .map_err(Error::from)?
        .map_err(Error::from)?
    else {
        return Ok(None);
    };
    let qualification = local.accounting().qualification().ok_or(Error::State)?;
    let native = qualification.native;
    let memory: Option<Binding> = if native.is_some() {
        units
            .state
            .acquire(|units| {
                units
                    .live(candidate.unit())
                    .map(|(binding, _)| binding.memory.native())
            })
            .map_err(Error::from)?
            .map_err(Error::from)?
    } else {
        None
    };
    if native.is_some() != memory.is_some() {
        return Err(Error::Protection.into());
    }
    let timing = &qualification.timing;
    let stop = qualification.stop;
    let estimate = timing.sample().ok_or(Error::Timing)?;
    if !timing.in_window(estimate, opens, shuts) {
        return Err(Error::Timing.into());
    }
    let planned = timing
        .stop(estimate, shuts, ceiling, stop)
        .ok_or(Error::Timing)?;
    let prepared = (|| {
        let mut timer = local.accounting().timer().ok_or(Error::State)?;
        let clock = timing.clock();
        let target = clock.count_for(planned).ok_or(Error::Timing)?;
        let armed = timer
            .confirmed_deadline()?
            .map(|deadline| clock.count_for(deadline).ok_or(Error::Timing))
            .transpose()?;
        match armed {
            None => timer.arm_at(planned)?,
            Some(old) if old > target => timer.advance_deadline(planned)?,
            Some(_) => {}
        }
        let confirmed = timer.coverage()?;
        let occupy = |held: &mut TurnAccess<'_>| {
            if let Some(memory) = memory {
                if Some(
                    memory
                        .check_execution(held)
                        .map_err(|_| Error::Protection)?,
                ) != native
                {
                    return Err(Error::Protection);
                }
            }
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("original Fund owners");
            room.check_candidate_ready(candidate)?;
            let wait_reply = units.funded_wait_reply(candidate.unit())?;
            let (binding, context) = units.live(candidate.unit())?;
            if binding.class != Class::Funded(fund)
                || !binding.affinity.fixed(processor)
                || !matches!(
                    binding.entry,
                    crate::cross::continuation::ExecutionEntry::Kernel(_)
                )
            {
                return Err(Error::Gone);
            }
            let link = memory.map(|memory| memory.original.id);
            if binding.memory.native().map(|memory| memory.original.id) != link
                || room.fund(processor, fund)?.link != link
            {
                return Err(Error::Protection);
            }
            let entry = binding.entry;
            let (begin, end) = binding.span.ok_or(Error::State)?;
            if !unsafe { local.permits_recovery_in(context, &(begin..end), native) } {
                return Err(Error::Unsupported);
            }
            let opening = timing.sample().ok_or(Error::Timing)?;
            if !timing.can_start(opening, opens, planned, confirmed, stop.start) {
                return Err(Error::Timing);
            }
            let occupancy = room.occupy_funded(fund, candidate, period, ceiling)?;
            // The prepaid Charge and preallocated local Meter become
            // Armed together. Dispatch can still be safely cancelled.
            local.arm_meter(occupancy);
            Ok((
                occupancy,
                context,
                entry,
                begin..end,
                binding.extension.is_some(),
                wait_reply,
            ))
        };
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&units.state).expect("Fund Unit");
        plan.insert(&room.state).expect("Fund Room");
        if let Some(memory) = memory {
            memory.plan(&mut plan).map_err(|_| Error::Protection)?;
        }
        Ok(plan
            .acquire(TurnMode::Slow, occupy)
            .map_err(Error::from)??)
    })();
    let (occupancy, context, entry, span, segment, wait_reply) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // No Charge or Start committed. Keep any native effect and
            // existing Sign coverage for the next dispatcher recheck.
            return Err(error);
        }
    };
    let start = Start {
        units,
        room,
        dispatchers: dispatchers.records,
        terminal,
        entry,
        funded: Some(FundEntry {
            id: fund,
            sign: sign.identity(),
            closes,
            wait_reply,
        }),
        stoppable: false,
        segment,
    };
    drop(qualification);
    Ok(Some((
        local,
        Prepared {
            occupancy,
            context,
            start,
            span,
            native,
            opens,
            planned,
        },
    )))
}

impl Prepared {
    fn enter(self, local: &LocalExecution<'static, Occupancy>) -> EntryOutcome {
        let Self {
            occupancy,
            context,
            start,
            span,
            native,
            opens,
            planned,
        } = self;
        let qualification = local
            .accounting()
            .qualification()
            .expect("original Fund timing");
        let timing = &qualification.timing;
        // A queued Turn release can wait on a remote successor. Recheck
        // after release. Once Charge and Armed Meter are published, a
        // missing final sample must produce an unused departure.
        let opening = local.accounting().timer().and_then(|mut timer| {
            let confirmed = timer.coverage().ok()?;
            timing.sample().filter(|sample| {
                timing.can_start(*sample, opens, planned, confirmed, qualification.stop.start)
            })
        });
        if !unsafe { local.start_meter(occupancy, context, native, opening) } {
            return EntryOutcome::Unused(occupancy);
        }
        unsafe {
            local.enter_recoverable(
                occupancy,
                native,
                TimerRecovery::Targeted(context),
                (&raw const start).cast(),
                span,
            )
        };
        // Receipt and original clock stay paired through retry. Sampling
        // here is the first ordinary read on the restored dispatcher.
        local.close_meter(occupancy, timing.sample());
        EntryOutcome::Measured(occupancy)
    }
}

native_fixture! {
    #[path = "../../../../tests/basis/execution/fund_unused.rs"]
    pub mod verification;
}
