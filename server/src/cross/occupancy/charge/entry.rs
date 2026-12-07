//! Program coverage and enter the exact paid Occupancy.
use super::{FundError, Reason as Error, settlement::vacate_funded};
use crate::cross::continuation::{UnitPool, current::FundEntry, with_unit_room};
use crate::{
    basis::{
        room::{Class, FundId, Occupancy, Room},
        sign::Sign,
    },
    cross::{
        continuation::check_funded_local as check_local,
        execution::DeadlineProgress,
        occupancy::entry::{Start, dispatcher},
        park::deadline::service_funded_deadlines,
    },
    metal::processor::treaty::{DispatchSet, Terminal, TimerRecovery},
};
#[cfg(limen_target)]
use crate::{
    cross::continuation::Current,
    metal::processor::treaty::{self, MeterExit},
};
use core::num::NonZeroUsize;

#[cfg(limen_target)]
pub(in crate::cross) fn end(current: &Current, terminal: Terminal, value: u64) -> ! {
    if !treaty::stop_ready() || !treaty::can_switch() {
        terminal.reject(format_args!("FAIL Fund terminal gate"));
    }
    let Ok(running) = current.running() else {
        terminal.reject(format_args!("FAIL Fund terminal gate"));
    };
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
    room.check_scope(units.scope).map_err(Error::from)?;
    let (processor, local) = dispatcher(room, dispatchers)?;
    check_local().map_err(Error::from)?;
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
        Ok(with_unit_room(units, room, |units, room| {
            room.check_candidate_ready(candidate)?;
            let wait_reply = units.funded_wait_reply(candidate.unit())?;
            let (binding, context) = units.live(candidate.unit())?;
            if binding.class != Class::Funded(fund) {
                return Err(Error::Gone);
            }
            let entry = binding.entry;
            let (begin, end) = binding.span.ok_or(Error::State)?;
            if !unsafe { local.permits_recovery(context, &(begin..end)) } {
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
        })?)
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
        native: None,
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
    // A queued Turn release can wait on a remote successor. Recheck after
    // all ordinary protection has ended so that latency cannot silently
    // consume the certified final entry margin.
    // Once Charge and Armed Meter are published, every failed final check
    // must take the unused-departure path rather than return early.
    let opening = local.accounting().timer().and_then(|mut timer| {
        let confirmed = timer.coverage().ok()?;
        timing
            .sample()
            .filter(|sample| timing.can_start(*sample, opens, planned, confirmed, stop.start))
    });
    if !unsafe { local.start_meter(occupancy, context, opening) } {
        // On an unsettled timer effect the exact unused receipts remain
        // pending and the dispatcher can retry vacate_funded.
        vacate_funded(units, room, dispatchers, fund, occupancy)?;
        return Err(Error::Timing.into());
    }
    unsafe {
        local.enter_recoverable(
            occupancy,
            TimerRecovery::Targeted(context),
            (&raw const start).cast(),
            span,
        )
    };
    // This is the first ordinary read on the physically restored
    // dispatcher. Receipt and original clock stay paired through retry.
    local.close_meter(occupancy, timing.sample());
    Ok(Some(occupancy))
}
