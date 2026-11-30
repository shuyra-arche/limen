//! One fixed-local Fund, sharing its original comparator with Sign.

use core::{
    cell::{Cell, RefCell, UnsafeCell},
    num::NonZeroUsize,
    ops::Range,
    ptr,
    time::Duration,
};

use super::{
    Current, DeadlineError, DeadlineProgress, Entry, Error, Execution, KernelBinding, Start,
};
use crate::{
    basis::{
        room::{LeaveDestination, Occupancy, Queue, Room},
        sign::Sign,
        unit::{End, UnitId},
    },
    metal::{
        chrono::treaty::{Deadline, LocalTiming, Meter, MeterReceipt, PreparedMeter},
        interrupt::treaty::{ReminderProgress, StopFailure, StopTimer},
        processor::treaty::extension::{ClaimError, Supply},
        processor::treaty::{self, Continuation, Interrupt},
        sync::treaty::TurnLock,
    },
};

pub use crate::basis::room::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};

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

struct Active<'clock> {
    context: &'static Continuation,
    meter: Meter<'clock, 'clock, Occupancy>,
    result: Option<u64>,
}

struct Closed {
    receipt: MeterReceipt<Occupancy>,
    result: Option<u64>,
}

enum State<'clock> {
    Idle,
    Armed(PreparedMeter<'clock, 'clock, Occupancy>),
    Measuring(Active<'clock>),
    Closed(Closed),
}

/// One original Timer and a finite ordinary schedule on an isolated processor.
/// Sign owns the absolute waits; Room owns the Periods and Charges.
pub struct Fund<'clock> {
    timing: LocalTiming<'clock>,
    config: FundConfig<'clock>,
    windows: NonZeroUsize,
    // Until Attach succeeds, this is the original unconsumed Room supply.
    periods: Cell<Option<&'static mut [PeriodRecord]>>,
    timer: UnsafeCell<&'clock mut dyn StopTimer<Failure = StopFailure>>,
    // The typed Sign is supplied explicitly by the resident dispatcher.
    // Its storage is borrowed for the original clock lifetime at admission.
    sign: usize,
    room: Cell<Option<&'static TurnLock<Room>>>,
    state: RefCell<State<'clock>>,
}

// Timer and metering state are accessed only after the original local entry
// is checked, with delivery masked. State borrows never span a native Unit
// transfer. The admitted resident Fund cannot move after preparing a Meter.
unsafe impl Sync for Fund<'_> {}

impl<'clock> Fund<'clock> {
    /// Bind the original local clock, resident Sign and settled comparator.
    ///
    /// # Safety
    /// The trusted platform must reserve this processor's funded execution
    /// supply and comparator for every supplied window and connect the
    /// original Timer Hook to this resident Fund. The borrowed source and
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
        let windows = NonZeroUsize::new(periods.len());
        let last = windows.and_then(|windows| Self::window_for(&timing, &config, windows));
        let result = if !ptr::eq(timer.clock(), timing.clock())
            || !ptr::eq(sign.clock, timing.clock())
            || config.quota < config.ceiling
            || config.ceiling.is_zero()
            || !PeriodRecord::accepts(periods)
            || !timing.window_valid(config.opens, config.shuts)
            || !last.is_some_and(|(_, shuts)| timing.window_valid(config.opens, shuts))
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
            config,
            windows: windows.expect("checked window count"),
            periods: Cell::new(Some(periods)),
            timer: UnsafeCell::new(timer),
            sign: ptr::from_ref(sign).addr(),
            room: Cell::new(None),
            state: RefCell::new(State::Idle),
        })
    }

    fn window_for(
        timing: &LocalTiming<'clock>,
        config: &FundConfig<'clock>,
        window: NonZeroUsize,
    ) -> Option<(Deadline<'clock>, Deadline<'clock>)> {
        let clock = timing.clock();
        let first = clock.count_for(config.opens)?;
        let width = clock.count_for(config.shuts)?.checked_sub(first)?;
        if width == 0 {
            return None;
        }
        let ordinal = u64::try_from(window.get()).ok()?;
        let shuts = first.checked_add(width.checked_mul(ordinal)?)?;
        if shuts == u64::MAX {
            return None;
        }
        let opens = shuts.checked_sub(width)?;
        Some((clock.deadline(opens), clock.deadline(shuts)))
    }

    fn window(&self, key: PeriodKey) -> Result<(Deadline<'clock>, Deadline<'clock>), Error> {
        if !key.belongs_to(self.id()) || key.window() > self.windows {
            return Err(Error::Gone);
        }
        Self::window_for(&self.timing, &self.config, key.window()).ok_or(Error::Timing)
    }

    pub(super) fn id(&self) -> usize {
        ptr::from_ref(self).addr()
    }

    fn check_local(&self) -> Result<(), Error> {
        if !treaty::stop_ready()
            || treaty::try_current_processor().map(|id| id.get())
                != Some(self.timing.clock().processor())
        {
            return Err(Error::Protection);
        }
        Ok(())
    }

    fn check_room(&self, room: &TurnLock<Room>) -> Result<(), Error> {
        if !self
            .room
            .get()
            .is_some_and(|original| ptr::eq(original, room))
        {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(super) fn check_segment(
        &self,
        room: &TurnLock<Room>,
        occupancy: Occupancy,
    ) -> Result<(), Error> {
        self.check_local()?;
        self.check_room(room)?;
        if matches!(&*self.state.borrow(), State::Measuring(active) if active.meter.occupancy() == occupancy)
        {
            Ok(())
        } else {
            Err(Error::State)
        }
    }

    fn check_sign<const N: usize>(&self, sign: &Sign<'_, N, Occupancy>) -> Result<(), Error> {
        if self.sign != ptr::from_ref(sign).addr() || !ptr::eq(sign.clock, self.timing.clock()) {
            return Err(Error::Timing);
        }
        Ok(())
    }

    pub(super) fn check_wait<const N: usize>(
        &self,
        current: &Current,
        sign: &Sign<'_, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        self.check_local()?;
        self.check_room(&current.execution.room)?;
        self.check_sign(sign)?;
        let occupancy = match &*self.state.borrow() {
            State::Measuring(active) => active.meter.occupancy(),
            _ => return Err(Error::State),
        };
        let (_, local) = current.execution.local()?;
        if occupancy.unit() != current.unit || local.running() != Some(occupancy) {
            return Err(Error::Gone);
        }
        // Shared dispatch supplies permit other processors to contend for
        // the Unit/Room Turn. Until a bounded Arm/exit protocol is admitted,
        // do not start that masked operation during a shared Fund occupancy.
        // A single supplied dispatcher is not itself a timing certificate.
        if current.execution.dispatchers.len() != 1 {
            return Err(Error::Unsupported);
        }
        let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
        let (_, last) =
            Self::window_for(&self.timing, &self.config, self.windows).ok_or(Error::Timing)?;
        let shuts = sign.clock.count_for(last).ok_or(Error::Timing)?;
        if count >= shuts {
            return Err(Error::Timing);
        }
        Ok(())
    }

    fn confirm_timer(&self) -> Result<(), FundError> {
        let timer = unsafe { &mut **self.timer.get() };
        if timer.pending_effect()?.is_some() {
            timer.confirm_effect()?;
        }
        // A live comparison can still cover an original Sign wait.
        Ok(())
    }

    /// Receive this Fund's original local Timer interrupt. The native
    /// return gate receives the same live Occupancy before leaving the Unit.
    pub fn on_timer(
        &self,
        execution: &Execution,
        interrupt: Interrupt<'_>,
    ) -> Result<bool, FundError> {
        if interrupt.processor().get() != self.timing.clock().processor() {
            return Err(Error::Protection.into());
        }
        self.check_room(&execution.room)?;
        let active = match &*self.state.borrow() {
            State::Measuring(active) => Some(active.meter.occupancy()),
            State::Idle | State::Closed(_) => None,
            State::Armed(_) => return Err(Error::State.into()),
        };
        let timer = unsafe { &mut **self.timer.get() };
        let receipt = match unsafe { timer.accept_interrupt(interrupt) } {
            Ok(None) => return Ok(false),
            Ok(Some(receipt)) => receipt,
            Err(error) => execution
                .terminal
                .reject(format_args!("FAIL Fund timer {error:?}")),
        };
        if let Some(active) = active {
            if let Err(error) = execution.request_stop(receipt, active) {
                // Any accepted comparison can be the only remaining stop
                // coverage. Leave the original occupancy even when Sign
                // supplied the earlier trigger. Never resume it uncovered.
                execution
                    .terminal
                    .reject(format_args!("FAIL Fund stop {error:?}"));
            }
        }
        Ok(true)
    }

    pub(super) fn end(&self, current: &Current, value: u64) -> ! {
        let execution = current.execution;
        let (_, local) = execution.local().expect("funded local execution");
        if self.check_local().is_err() || !treaty::can_switch() {
            execution
                .terminal
                .reject(format_args!("FAIL Fund terminal gate"));
        }
        let (occupancy, context) = {
            let mut state = self.state.borrow_mut();
            let State::Measuring(active) = &mut *state else {
                execution
                    .terminal
                    .reject(format_args!("FAIL Fund terminal occupation"));
            };
            let occupancy = active.meter.occupancy();
            if local.running() != Some(occupancy) || current.unit != occupancy.unit() {
                execution
                    .terminal
                    .reject(format_args!("FAIL Fund terminal gate"));
            }
            active.result = Some(value);
            (occupancy, active.context)
        };
        unsafe { local.leave(occupancy, context) };
        execution
            .terminal
            .reject(format_args!("FAIL Fund terminal continuation resumed"));
    }
}

impl Execution {
    pub fn attach_fund(&'static self, fund: &'static Fund<'static>) -> Result<(), FundError> {
        let (processor, _) = self.dispatcher()?;
        fund.check_local()?;
        if fund.room.get().is_some() {
            return Err(Error::Busy.into());
        }
        self.room
            .acquire(|room| {
                let records = fund
                    .periods
                    .take()
                    .ok_or(crate::basis::room::Error::State)?;
                if let Err((error, records)) =
                    room.attach_fund(processor, fund.id(), fund.config.quota, records)
                {
                    fund.periods.set(Some(records));
                    return Err(error);
                }
                fund.room.set(Some(&self.room));
                Ok::<_, crate::basis::room::Error>(())
            })
            .map_err(Error::from)?
            .map_err(Error::from)?;
        Ok(())
    }

    pub fn funded_period(&self, fund: &Fund<'_>) -> Result<PeriodKey, FundError> {
        let (processor, _) = self.dispatcher()?;
        fund.check_local()?;
        fund.check_room(&self.room)?;
        Ok(self
            .room
            .acquire(|room| room.funded_period(processor, fund.id()))
            .map_err(Error::from)?
            .map_err(Error::from)?)
    }

    /// Observe a previously closed, immutable original Period.
    pub fn closed_funded_period(
        &self,
        fund: &Fund<'_>,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, FundError> {
        let (processor, _) = self.dispatcher()?;
        fund.check_local()?;
        fund.check_room(&self.room)?;
        Ok(self
            .room
            .acquire(|room| room.closed_period(processor, fund.id(), key))
            .map_err(Error::from)?
            .map_err(Error::from)?)
    }

    /// Close the exact old window after its boundary is reached and its
    /// execution and charge are settled. Open the next pre-admitted window,
    /// if any; the final close exhausts the finite schedule.
    /// Neither the original Sign registrations nor the Timer are changed.
    pub fn advance_funded_period(
        &self,
        fund: &Fund<'_>,
        expected: PeriodKey,
    ) -> Result<PeriodSettlement, FundError> {
        let (processor, _) = self.dispatcher()?;
        fund.check_local()?;
        fund.check_room(&self.room)?;
        if !matches!(*fund.state.borrow(), State::Idle) {
            return Err(Error::Busy.into());
        }
        let (_, shuts) = fund.window(expected)?;
        Ok(self
            .room
            .acquire(|room| {
                if room.funded_period(processor, fund.id())? != expected {
                    return Err(crate::basis::room::Error::Gone);
                }
                let sample = fund
                    .timing
                    .sample()
                    .ok_or(crate::basis::room::Error::Timing)?;
                if !fund.timing.reached(sample, shuts) {
                    return Err(crate::basis::room::Error::Timing);
                }
                room.advance_period(processor, fund.id(), expected)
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
        &self,
        fund: &'static Fund<'static>,
        entry: Entry,
        span: Range<usize>,
    ) -> Result<UnitId, Error> {
        let affinity = self.funded_processor(fund)?;
        if span.is_empty() {
            return Err(Error::State);
        }
        self.publish_unit(KernelBinding {
            entry,
            affinity: Some(affinity),
            queue: Queue::Funded(fund.id()),
            nest: None,
            cage: None,
            span: Some((span.start, span.end)),
            extension: None,
        })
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
        &self,
        fund: &'static Fund<'static>,
        entry: Entry,
        supply: &'static Supply,
    ) -> Result<UnitId, Error> {
        let processor = self.funded_processor(fund)?;
        let span = supply.recovery().ok_or(Error::Unsupported)?;
        let lease = supply.claim(processor).map_err(|error| match error {
            ClaimError::Busy => Error::Busy,
            ClaimError::Processor => Error::Unsupported,
        })?;
        self.publish_unit(KernelBinding {
            entry,
            affinity: Some(processor),
            queue: Queue::Funded(fund.id()),
            nest: None,
            cage: None,
            span: Some(span),
            extension: Some(lease),
        })
    }

    fn funded_processor(
        &self,
        fund: &Fund<'_>,
    ) -> Result<crate::metal::processor::treaty::ProcessorId, Error> {
        fund.check_local()?;
        fund.check_room(&self.room)?;
        // The initial local Nest has not qualified the funded native
        // entry and stop profile with its new translation environment.
        if self.profile == super::KernelProfile::LocalNest {
            return Err(Error::Unsupported);
        }
        treaty::try_current_processor().ok_or(Error::Protection)
    }

    /// Recheck the bound Sign on the original comparator, without a live
    /// Charge. An expired setting is left for its actual native receiver.
    pub fn service_funded_deadlines<const N: usize>(
        &self,
        fund: &Fund<'_>,
        sign: &Sign<'_, N, Occupancy>,
        budget: NonZeroUsize,
    ) -> Result<DeadlineProgress, FundError> {
        self.dispatcher()?;
        fund.check_local()?;
        fund.check_room(&self.room)?;
        fund.check_sign(sign)?;
        if !matches!(*fund.state.borrow(), State::Idle) {
            return Err(Error::Busy.into());
        }
        let (next, due) = self.settle_deadlines(sign, budget.get().min(N))?;
        let timer = unsafe { &mut **fund.timer.get() };
        let progress = Self::program_deadlines(sign, timer, next, due)?;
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
        &'static self,
        fund: &'static Fund<'static>,
        sign: &Sign<'_, N, Occupancy>,
    ) -> Result<Option<Occupancy>, FundError> {
        let (processor, local) = self.dispatcher()?;
        fund.check_local()?;
        fund.check_room(&self.room)?;
        if !matches!(*fund.state.borrow(), State::Idle) {
            return Err(Error::Busy.into());
        }
        match self.service_funded_deadlines(fund, sign, NonZeroUsize::MIN)? {
            DeadlineProgress::Armed | DeadlineProgress::Idle => {}
            DeadlineProgress::Recheck | DeadlineProgress::AwaitInterrupt => {
                return Err(Error::Busy.into());
            }
        }
        let config = &fund.config;
        let Some((unit, period)) = self
            .room
            .acquire(|room| room.funded_candidate(processor, fund.id(), config.ceiling))
            .map_err(Error::from)?
            .map_err(Error::from)?
        else {
            return Ok(None);
        };
        let (opens, shuts) = fund.window(period)?;
        let estimate = fund.timing.sample().ok_or(Error::Timing)?;
        if !fund.timing.in_window(estimate, opens, shuts) {
            return Err(Error::Timing.into());
        }
        let planned = fund
            .timing
            .stop(estimate, shuts, config.ceiling, config.stop)
            .ok_or(Error::Timing)?;
        let prepared = (|| {
            let timer = unsafe { &mut **fund.timer.get() };
            let clock = fund.timing.clock();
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
            Ok(self.with_unit_room(|units, room| {
                let (binding, context) = units.live(unit)?;
                let entry = binding.entry;
                let (begin, end) = binding.span.ok_or(Error::State)?;
                if !unsafe { local.permits_recovery(context, &(begin..end)) } {
                    return Err(Error::Unsupported);
                }
                let opening = fund.timing.sample().ok_or(Error::Timing)?;
                if !fund
                    .timing
                    .can_start(opening, opens, planned, confirmed, config.stop.start)
                {
                    return Err(Error::Timing);
                }
                let occupancy =
                    room.occupy_funded(processor, fund.id(), unit, period, config.ceiling)?;
                // The prepaid Charge and preallocated local Meter become
                // Armed together. Dispatch can still be safely cancelled.
                *fund.state.borrow_mut() =
                    State::Armed(PreparedMeter::new(&fund.timing, occupancy));
                Ok((
                    occupancy,
                    context,
                    entry,
                    begin..end,
                    binding.extension.is_some(),
                ))
            })?)
        })();
        let (occupancy, context, entry, span, segment) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                // No Charge or Start committed. Keep any native effect and
                // existing Sign coverage for the next dispatcher recheck.
                return Err(error);
            }
        };
        let start = Start {
            execution: self,
            entry,
            fund: Some(fund),
            segment,
        };
        // A queued Turn release can wait on a remote successor. Recheck after
        // all ordinary protection has ended so that latency cannot silently
        // consume the certified final entry margin.
        let opening = {
            let timer = unsafe { &mut **fund.timer.get() };
            let confirmed = timer.coverage().ok();
            fund.timing.sample().filter(|sample| {
                confirmed.is_some_and(|target| {
                    fund.timing
                        .can_start(*sample, opens, planned, target, config.stop.start)
                })
            })
        };
        let started = {
            let mut state = fund.state.borrow_mut();
            // Delivery is masked, and this borrow excludes another state
            // observer. The replacement is internal to this transition.
            let State::Armed(prepared) = core::mem::replace(&mut *state, State::Idle) else {
                unreachable!("original prepared occupancy");
            };
            assert!(prepared.occupancy() == occupancy);
            let started = match opening {
                Some(sample) => prepared.start(sample),
                None => Err(prepared),
            };
            match started {
                Ok(meter) => {
                    *state = State::Measuring(Active {
                        context,
                        meter,
                        result: None,
                    });
                    true
                }
                Err(prepared) => {
                    unsafe { local.cancel_unstarted(occupancy) };
                    *state = State::Closed(Closed {
                        receipt: prepared.unused(),
                        result: None,
                    });
                    false
                }
            }
        };
        if !started {
            // On an unsettled timer effect the exact unused receipts remain
            // pending and the dispatcher can retry vacate_funded.
            self.vacate_funded(fund, occupancy)?;
            return Err(Error::Timing.into());
        }
        unsafe { local.enter_recoverable(occupancy, context, (&raw const start).cast(), span) };
        // This is the first ordinary read on the physically restored
        // dispatcher. Receipt and original clock stay paired through retry.
        let end = fund.timing.sample();
        let mut state = fund.state.borrow_mut();
        let State::Measuring(active) = core::mem::replace(&mut *state, State::Idle) else {
            unreachable!("original measuring occupancy");
        };
        *state = State::Closed(Closed {
            receipt: active.meter.close(end),
            result: active.result,
        });
        Ok(Some(occupancy))
    }

    pub fn vacate_funded(
        &self,
        fund: &Fund<'_>,
        occupancy: Occupancy,
    ) -> Result<ChargeSettlement, FundError> {
        fund.check_local()?;
        fund.check_room(&self.room)?;
        let (_, local) = self.dispatcher()?;
        let mut state = fund.state.borrow_mut();
        let State::Closed(closed) = &*state else {
            return Err(Error::Gone.into());
        };
        let leave = local
            .stopped()
            .filter(|leave| leave.occupancy() == occupancy)
            .ok_or(Error::Gone)?;
        if closed.receipt.occupancy() != occupancy {
            return Err(Error::Gone.into());
        }
        let destination = match (
            closed.result,
            leave.suspended() || leave.unused(),
            leave.discarded(),
        ) {
            (None, true, false) => Some(LeaveDestination::Ready),
            (Some(_), false, false) => Some(LeaveDestination::Release),
            // Cooperative Wait already published its exact destination with
            // Sign before physically leaving the Unit.
            (None, false, false) => None,
            _ => return Err(Error::State.into()),
        };
        fund.confirm_timer()?;
        let result = self.with_unit_room(|units, room| {
            let State::Closed(closed) = &*state else {
                unreachable!("original closed occupancy");
            };
            units.live(occupancy.unit())?;
            let result = room.settle_funded(fund.id(), leave, &closed.receipt, destination)?;
            if let Some(value) = closed.result {
                units
                    .begin_end(occupancy.unit(), End::Returned { value })
                    .expect("original live Unit");
            }
            local.settle(leave);
            *state = State::Idle;
            Ok(result)
        })?;
        Ok(result)
    }
}
