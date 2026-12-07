//! One fixed-local Fund, sharing its original comparator with Sign.

use core::{num::NonZeroUsize, ops::Range, ptr, time::Duration};

use super::{
    DeadlineError, DeadlineProgress, Entry, Error, KernelBinding, UnitPool,
    creation::immediate::publish_unit,
    current::Start,
    dispatch::dispatcher,
    establishment::qualify_attachment,
    wait::{program_deadlines, settle_deadlines},
    with_unit_room,
};
use crate::{
    basis::{
        room::{
            ChargeSettlement, Class, FundId, LeaveDestination, Occupancy, PeriodKey, PeriodRecord,
            PeriodSettlement, Room, Schedule,
        },
        sign::{DeadlineFailure, Sign, SignId},
        unit::{End, FundedWaitOutcome, FundedWaitReply, KernelProfile, UnitId},
    },
    metal::{
        chrono::treaty::{Deadline, LocalTiming, StopBounds},
        interrupt::treaty::{ReminderProgress, StopFailure, StopTimer},
        processor::treaty::extension::{ClaimError, Supply},
        processor::treaty::{
            self, DispatchSet, LocalExecution, MeterExit, ProcessorId, Terminal, TimerRecovery,
        },
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

#[cfg(limen_target)]
use super::Current;

#[derive(Clone, Copy)]
pub(super) struct FundEntry {
    pub(super) id: FundId,
    pub(super) sign: SignId,
    pub(super) closes: u64,
    pub(super) wait_reply: &'static FundedWaitReply,
}

pub struct FundConfig<'clock> {
    /// First certified ordinary window. The supplied record count fixes the
    /// number of contiguous equal-width windows at this original quota.
    pub opens: Deadline<'clock>,
    pub shuts: Deadline<'clock>,
    pub quota: Duration,
    pub ceiling: Duration,
    pub stop: crate::metal::chrono::treaty::StopBounds,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FundError {
    Execution(Error),
    Timer(StopFailure),
}

/// Rejection leaves the original comparator and its effects with the caller.
pub struct FundEstablishFailure<'clock> {
    pub timer: &'clock mut dyn StopTimer<Failure = StopFailure>,
    pub periods: &'static mut [PeriodRecord],
    pub reason: FundError,
}

impl core::fmt::Debug for FundEstablishFailure<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.reason.fmt(formatter)
    }
}

impl From<Error> for FundError {
    fn from(value: Error) -> Self {
        Self::Execution(value)
    }
}

impl From<StopFailure> for FundError {
    fn from(value: StopFailure) -> Self {
        Self::Timer(value)
    }
}

impl From<DeadlineError<StopFailure>> for FundError {
    fn from(value: DeadlineError<StopFailure>) -> Self {
        match value {
            DeadlineError::Execution(error) => Self::Execution(error),
            DeadlineError::Timer(error) => Self::Timer(error),
        }
    }
}

/// Linear supplies and proofs for one unaccepted funded participation.
pub struct PreparedFund<'clock> {
    timing: LocalTiming<'clock>,
    schedule: Schedule<'clock>,
    stop: StopBounds,
    periods: &'static mut [PeriodRecord],
    comparator: &'clock mut dyn StopTimer<Failure = StopFailure>,
    sign: SignId,
}

impl<'clock> PreparedFund<'clock> {
    /// Bind the original local clock, resident Sign and settled comparator.
    ///
    /// # Safety
    /// The trusted platform must reserve this processor's funded execution
    /// supply and comparator for every supplied window and connect the
    /// original Timer Hook to the funded dispatcher. The borrowed source and
    /// Sign must remain resident; only the original dispatcher and its
    /// non-nested receiver access them. Keep the actual timer routing,
    /// priority, and interrupt profile qualified for the entire admission.
    /// No other enabled interrupt may bypass this bounded stop contract.
    /// The caller certifies the whole finite schedule, including its quota
    /// per window and the resources to service Sign across boundaries.
    /// Supply timing bounds for this exact machine, IRQ configuration,
    /// permitted native spans and Rust entry and exit tails.
    /// Account for programming, delivery and masking,
    /// the machine switch, and the final meter read. A nominal frequency
    /// or observed emulator timing does not establish those bounds.
    pub unsafe fn new<const N: usize>(
        timer: &'clock mut dyn StopTimer<Failure = StopFailure>,
        timing: LocalTiming<'clock>,
        config: FundConfig<'clock>,
        sign: &'clock Sign<'clock, N, Occupancy>,
        periods: &'static mut [PeriodRecord],
    ) -> Result<Self, FundEstablishFailure<'clock>> {
        let schedule = Schedule::new(
            &timing,
            config.opens,
            config.shuts,
            config.quota,
            config.ceiling,
            periods,
        );
        let result = if !ptr::eq(timer.clock(), timing.clock())
            || !ptr::eq(sign.clock, timing.clock())
            || schedule.is_none()
        {
            Err(Error::Timing.into())
        } else {
            match timer.confirmed_deadline() {
                Ok(None) => Ok(()),
                Ok(Some(_)) => Err(Error::Busy.into()),
                Err(error) => Err(error.into()),
            }
        };
        if let Err(reason) = result {
            return Err(FundEstablishFailure {
                timer,
                periods,
                reason,
            });
        }
        Ok(Self {
            timing,
            schedule: schedule.expect("checked original Room schedule"),
            stop: config.stop,
            periods,
            comparator: timer,
            sign: sign.identity(),
        })
    }

    /// Abandon unaccepted admission and return its original linear supplies.
    pub fn return_supply(
        self,
    ) -> (
        &'clock mut dyn StopTimer<Failure = StopFailure>,
        &'static mut [PeriodRecord],
    ) {
        (self.comparator, self.periods)
    }
}

/// Attachment rejection retains every original unconsumed supply.
pub struct FundAttachFailure {
    pub prepared: PreparedFund<'static>,
    pub reason: FundError,
}

impl core::fmt::Debug for FundAttachFailure {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.reason.fmt(formatter)
    }
}

pub fn attach_fund(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    prepared: PreparedFund<'static>,
) -> Result<FundId, FundAttachFailure> {
    let (processor, local) = match qualify_attachment(room, dispatchers) {
        Ok(local) => local,
        Err(reason) => {
            return Err(FundAttachFailure {
                prepared,
                reason: reason.into(),
            });
        }
    };
    if !treaty::stop_ready() || processor.get() != prepared.timing.clock().processor() {
        return Err(FundAttachFailure {
            prepared,
            reason: Error::Protection.into(),
        });
    }
    if !local.accounting().available() {
        return Err(FundAttachFailure {
            prepared,
            reason: Error::Busy.into(),
        });
    }
    let mut original = Some(prepared);
    let result = room.state.acquire(|state| {
        let position = state.attachment_position(processor)?;
        let id = room.fund_identity(position);
        let prepared = original.take().expect("original unaccepted Fund");
        state.attach_fund(
            processor,
            id,
            prepared.schedule,
            prepared.sign,
            prepared.periods,
        );
        local
            .accounting()
            .attach(prepared.comparator, prepared.timing, prepared.stop);
        Ok::<_, crate::basis::room::Error>(id)
    });
    match result {
        Ok(Ok(id)) => Ok(id),
        Ok(Err(error)) => Err(FundAttachFailure {
            prepared: original.expect("unaccepted Fund"),
            reason: Error::from(error).into(),
        }),
        Err(error) => Err(FundAttachFailure {
            prepared: original.expect("unaccepted Fund"),
            reason: Error::from(error).into(),
        }),
    }
}

/// Close this funded participation to new Unit admissions. Units admitted
/// before this transition retain their original schedule, quota and Sign.
pub fn begin_fund_detach(room: &Room, fund: FundId) -> Result<(), FundError> {
    room.state
        .acquire(|state| state.begin_fund_detach(fund))
        .map_err(Error::from)?
        .map_err(Error::from)?;
    Ok(())
}

/// Linear supplies released by the original funded dispatcher. Each closed
/// period record retains its immutable account until its owner reuses it.
pub struct DetachedFund {
    pub comparator: &'static mut dyn StopTimer<Failure = StopFailure>,
    pub periods: &'static mut [PeriodRecord],
}

/// Retire a fully settled finite schedule on its original dispatcher.
/// A live admission, outstanding Charge, unsettled timer or Sign registration
/// retains the original Fund and all its supplies for a later retry.
pub fn detach_fund<const N: usize>(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<DetachedFund, FundError> {
    let (processor, local) = dispatcher(room, dispatchers)?;
    check_local()?;
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&sign.deadlines).expect("Sign owner");
    let detached = plan
        .acquire(TurnMode::Slow, |held| -> Result<_, FundError> {
            let (room, deadlines) = held
                .access_pair(&room.state, &sign.deadlines)
                .expect("Room and Sign");
            if room.fund(processor, fund).map_err(Error::from)?.sign != sign.identity() {
                return Err(Error::Timing.into());
            }
            room.check_fund_detach(processor, fund)
                .map_err(Error::from)?;
            if deadlines.earliest().is_some()
                || deadlines.due().is_some()
                || deadlines.mixed()
                || local.running().is_some()
                || local.stopped().is_some()
                || !local.accounting().idle()
            {
                return Err(Error::Busy.into());
            }
            {
                let timer = local.accounting().timer().ok_or(Error::Gone)?;
                if timer.pending_effect()?.is_some() || timer.confirmed_deadline()?.is_some() {
                    return Err(Error::Busy.into());
                }
            }
            let periods = room
                .detach_fund(processor, fund)
                .expect("Fund checked under this Turn");
            let comparator = local.accounting().detach();
            Ok(DetachedFund {
                comparator,
                periods,
            })
        })
        .map_err(Error::from)??;
    Ok(detached)
}

#[cfg(limen_target)]
pub(super) fn end(current: &Current, terminal: Terminal, value: u64) -> ! {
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

fn confirm_timer(local: &LocalExecution<'_, Occupancy>) -> Result<(), FundError> {
    let mut timer = local.accounting().timer().ok_or(Error::State)?;
    if timer.pending_effect()?.is_some() {
        timer.confirm_effect()?;
    }
    Ok(())
}

fn check_local() -> Result<ProcessorId, Error> {
    if !treaty::stop_ready() {
        return Err(Error::Protection);
    }
    treaty::try_current_processor().ok_or(Error::Protection)
}

/// Close the exact old window after its boundary is reached and its
/// execution and charge are settled. Open the next pre-admitted window,
/// if any; the final close exhausts the finite schedule.
/// Neither the original Sign registrations nor the Timer are changed.
pub fn advance_funded_period(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    expected: PeriodKey,
) -> Result<PeriodSettlement, FundError> {
    let (processor, local) = dispatcher(room, dispatchers)?;
    check_local()?;
    if !local.accounting().idle() {
        return Err(Error::Busy.into());
    }
    let qualification = local.accounting().qualification().ok_or(Error::State)?;
    let timing = &qualification.timing;
    Ok(room
        .state
        .acquire(|room| {
            if room.funded_period(processor, fund)? != expected {
                return Err(crate::basis::room::Error::Gone);
            }
            let (_, shuts) = room
                .fund(processor, fund)?
                .schedule
                .window(fund, expected)
                .ok_or(crate::basis::room::Error::Gone)?;
            let sample = timing.sample().ok_or(crate::basis::room::Error::Timing)?;
            if !timing.reached(sample, shuts) {
                return Err(crate::basis::room::Error::Timing);
            }
            room.advance_period(processor, fund, expected)
        })
        .map_err(Error::from)?
        .map_err(Error::from)?)
}

/// A funded Unit uses the exact Timer profile for every admission.
///
/// # Safety
/// In addition to the fixed-local kernel entry requirements, the entry
/// must enable IRQs only within the approved resident native span,
/// with publication ordered before enabling delivery. It must close
/// that span with IRQs masked. Every live value at an interrupted PC
/// must permit suspension and later resumption on this same processor.
/// While masked, the start and exit paths must fit the Fund's certified
/// bounds. The span may not take ordinary locks or alter machine setup.
pub unsafe fn create_funded(
    units: &UnitPool,
    room: &Room,
    fund: FundId,
    entry: Entry,
    span: Range<usize>,
) -> Result<UnitId, Error> {
    let affinity = funded_processor(units, room, fund)?;
    if span.is_empty() {
        return Err(Error::State);
    }
    let mut binding = KernelBinding::new(entry, Some(affinity));
    binding.class = Class::Funded(fund);
    binding.span = Some((span.start, span.end));
    publish_unit(units, binding)
}

/// Admit the original native segment under this Fund's recoverable span.
///
/// # Safety
/// In addition to `create_funded` and `create_segment`, the certified
/// bounds cover the Unit's whole masked prefix and tail, all possible
/// first-use initialization, and complete native save and restore. The
/// body does not invoke Pause. The certified IRQ range is exactly the
/// range on the supplied native segment.
pub unsafe fn create_funded_segment(
    units: &UnitPool,
    room: &Room,
    fund: FundId,
    entry: Entry,
    supply: &'static Supply,
) -> Result<UnitId, Error> {
    let processor = funded_processor(units, room, fund)?;
    let span = supply.recovery().ok_or(Error::Unsupported)?;
    let lease = supply.claim(processor).map_err(|error| match error {
        ClaimError::Busy => Error::Busy,
        ClaimError::Processor => Error::Unsupported,
    })?;
    let mut binding = KernelBinding::new(entry, Some(processor));
    binding.class = Class::Funded(fund);
    binding.span = Some(span);
    binding.extension = Some(lease);
    publish_unit(units, binding)
}

fn funded_processor(units: &UnitPool, room: &Room, fund: FundId) -> Result<ProcessorId, Error> {
    let processor = check_local()?;
    room.check_scope(units.scope)?;
    // The installed Nest profile has not admitted the funded stop path.
    if units.profile == KernelProfile::Context {
        return Err(Error::Unsupported);
    }
    room.state
        .acquire(|room| room.fund(processor, fund).map(|_| ()))??;
    Ok(processor)
}

/// Recheck the bound Sign on the original comparator, without a live
/// Charge. An expired setting is left for its actual native receiver.
pub fn service_funded_deadlines<const N: usize>(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
    budget: NonZeroUsize,
) -> Result<DeadlineProgress, FundError> {
    let (processor, local) = dispatcher(room, dispatchers)?;
    check_local()?;
    let qualification = local.accounting().qualification().ok_or(Error::State)?;
    let original = room
        .state
        .acquire(|room| room.fund(processor, fund).map(|fund| fund.sign))
        .map_err(Error::from)?
        .map_err(Error::from)?;
    if original != sign.identity() || !ptr::eq(sign.clock, qualification.timing.clock()) {
        return Err(Error::Timing.into());
    }
    if !local.accounting().idle() {
        return Err(Error::Busy.into());
    }
    let (next, due) = settle_deadlines(room, sign, budget.get().min(N))?;
    let mut timer = local.accounting().timer().ok_or(Error::State)?;
    let progress = program_deadlines(sign, &mut **timer, next, due)?;
    if next.is_none() && !due && progress == DeadlineProgress::Armed {
        // There is no live Charge or Sign registration left to cover.
        // All publication of these local waits occurs on this processor.
        return Ok(match unsafe { timer.settle_idle() }? {
            ReminderProgress::Idle => DeadlineProgress::Idle,
            ReminderProgress::Armed => DeadlineProgress::Armed,
            ReminderProgress::AwaitInterrupt => DeadlineProgress::AwaitInterrupt,
            ReminderProgress::Recheck => DeadlineProgress::Recheck,
        });
    }
    Ok(progress)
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
    check_local()?;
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

pub fn vacate_funded(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    occupancy: Occupancy,
) -> Result<ChargeSettlement, FundError> {
    settle_funded::<0>(units, room, dispatchers, fund, occupancy, None)
}

/// Settle the original Charge, Meter and Leave, using the original Sign for
/// a deferred funded wait. A deferred wait with the wrong Sign leaves the receipts available.
pub fn vacate_funded_with_sign<const N: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    occupancy: Occupancy,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<ChargeSettlement, FundError> {
    settle_funded(units, room, dispatchers, fund, occupancy, Some(sign))
}

fn settle_funded<const N: usize>(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    occupancy: Occupancy,
    sign: Option<&Sign<'_, N, Occupancy>>,
) -> Result<ChargeSettlement, FundError> {
    check_local()?;
    room.check_scope(units.scope).map_err(Error::from)?;
    let (processor, local) = dispatcher(room, dispatchers)?;
    let leave = local
        .stopped()
        .filter(|leave| leave.occupancy() == occupancy)
        .ok_or(Error::Gone)?;
    let closed = local.accounting().closed(occupancy).ok_or(Error::Gone)?;
    if let Some(MeterExit::Deadline(count)) = closed.result {
        let sign = sign.ok_or(Error::Unsupported)?;
        if leave.suspended() || leave.unused() || leave.discarded() {
            return Err(Error::State.into());
        }
        // A retry may supply different identifiers. Do not change its timer
        // or Sign before checking the original local owners.
        room.state
            .acquire(|room| {
                room.check_funded(fund, occupancy)?;
                if room.fund(processor, fund)?.sign != sign.identity() {
                    return Err(crate::basis::room::Error::Timing);
                }
                Ok(())
            })
            .map_err(Error::from)?
            .map_err(Error::from)?;
        confirm_timer(&local)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&units.state).expect("Unit owner");
        plan.insert(&room.state).expect("Room owner");
        plan.insert(&sign.deadlines).expect("Sign owner");
        let result = plan
            .acquire(TurnMode::Slow, |held| {
                if held
                    .access(&units.state)
                    .expect("original Unit")
                    .live(occupancy.unit())?
                    .0
                    .class
                    != Class::Funded(fund)
                {
                    return Err(Error::Gone);
                }
                let (room, deadlines) = held
                    .access_pair(&room.state, &sign.deadlines)
                    .expect("Room and Sign");
                room.check_funded(fund, occupancy)?;
                let now = sign.clock.sample().ok_or(Error::Timing)?.count();
                let (registration, outcome) = if now >= count {
                    (None, FundedWaitOutcome::Accepted)
                } else {
                    match deadlines.arm(occupancy, count) {
                        Ok(registration) => (Some(registration), FundedWaitOutcome::Accepted),
                        Err(DeadlineFailure::Capacity) => (None, FundedWaitOutcome::Capacity),
                        Err(DeadlineFailure::IdentityExhausted) => {
                            (None, FundedWaitOutcome::IdentityExhausted)
                        }
                        Err(error) => return Err(error.into()),
                    }
                };
                let destination =
                    registration.map_or(LeaveDestination::Ready, LeaveDestination::Wait);
                match room.settle_funded(fund, leave, &closed.receipt, Some(destination)) {
                    Ok(settled) => {
                        held.access(&units.state)
                            .expect("original Unit")
                            .complete_funded_wait(occupancy.unit(), outcome);
                        drop(closed);
                        local.settle_meter(leave);
                        Ok(settled)
                    }
                    Err(error) => {
                        if let Some(registration) = registration {
                            deadlines
                                .unarm(registration, occupancy)
                                .expect("just reserved");
                        }
                        Err(error.into())
                    }
                }
            })
            .map_err(Error::from)??;
        return Ok(result);
    }
    let destination = match (
        closed.result,
        leave.suspended() || leave.unused(),
        leave.discarded(),
    ) {
        (None, true, false) => Some(LeaveDestination::Ready),
        (Some(MeterExit::Returned(_)), false, false) => Some(LeaveDestination::Release),
        // Cooperative Wait already published its exact destination with
        // Sign before physically leaving the Unit.
        (None, false, false) => None,
        _ => return Err(Error::State.into()),
    };
    room.state
        .acquire(|room| room.check_funded(fund, occupancy))
        .map_err(Error::from)?
        .map_err(Error::from)?;
    confirm_timer(&local)?;
    let result = with_unit_room(units, room, |units, room| {
        let (binding, _) = units.live(occupancy.unit())?;
        if binding.class != Class::Funded(fund) {
            return Err(Error::Gone);
        }
        let result = room.settle_funded(fund, leave, &closed.receipt, destination)?;
        if let Some(MeterExit::Returned(value)) = closed.result {
            units
                .begin_end(occupancy.unit(), End::Returned { value })
                .expect("original live Unit");
        }
        drop(closed);
        local.settle_meter(leave);
        Ok(result)
    })?;
    Ok(result)
}
