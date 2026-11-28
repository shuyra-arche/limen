//! One native local Fund acceptance, independent of the stop source and ISA.

use core::{
    mem::MaybeUninit,
    num::{NonZeroU64, NonZeroUsize},
    ops::Range,
    sync::atomic::{AtomicU8, AtomicU64, Ordering},
    time::Duration,
};

use kernel::{
    basis::{
        execution::{Current, DeadlineProgress, Error, Execution, Fund, FundConfig, PeriodRecord},
        sign::Sign,
        unit::{End, Lifecycle},
    },
    metal::{
        chrono::treaty::{Clock, LocalTiming, StopBounds, TimingBounds},
        interrupt::treaty::{StopFailure, StopTimer},
        platform::boot::treaty::write,
        processor::treaty::Interrupt,
    },
};

const QUOTA: Duration = Duration::from_secs(2);
const CEILING: Duration = Duration::from_millis(800);
const STOP: StopBounds = StopBounds {
    elapsed: Duration::from_millis(400),
    charged: Duration::from_millis(400),
    start: Duration::from_millis(50),
};
const RETURNED: u64 = 37;

static mut SIGN: MaybeUninit<Sign<'static, 1>> = MaybeUninit::uninit();
static mut FUND: MaybeUninit<Fund<'static>> = MaybeUninit::uninit();
static mut PERIODS: [PeriodRecord; 1] = [PeriodRecord::EMPTY];
static mut EXECUTION: Option<&'static Execution> = None;
static ENTRIES: AtomicU8 = AtomicU8::new(0);
static INTERRUPTS: AtomicU8 = AtomicU8::new(0);
static FINISH: AtomicU8 = AtomicU8::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(0);

fn fund() -> &'static Fund<'static> {
    unsafe { (&*(&raw const FUND)).assume_init_ref() }
}

pub(super) fn interrupt(_: &(), capture: Interrupt<'_>) {
    let execution = unsafe { (&raw const EXECUTION).read() }.unwrap();
    if fund().on_timer(execution, capture).unwrap() {
        INTERRUPTS.fetch_add(1, Ordering::Release);
    }
}

pub(super) struct Scenario {
    pub(super) span: Range<usize>,
    pub(super) work: fn(&mut Current) -> u64,
    // Fixture-only assumption; the backend's nominal rate is not a proof.
    pub(super) rate_error_hertz: u64,
    pub(super) wait_receipt: unsafe fn(*const u8, u64),
    pub(super) marker: &'static str,
    pub(super) complete: fn() -> !,
}

/// The caller has installed the original masked native receiver and owns
/// the actual comparator. Only the shared acceptance assertions live here.
pub(super) fn run(
    execution: &'static Execution,
    clock: &'static Clock,
    timer: &'static mut dyn StopTimer<Failure = StopFailure>,
    scenario: Scenario,
) -> ! {
    let frequency = clock.frequency();
    let start = clock.sample().unwrap().count();
    let limit = start + 6 * frequency.get();
    LIMIT.store(limit, Ordering::Relaxed);
    // The explicit QEMU fixture profile exercises actual entry, IRQ and
    // accounting; these assumed bounds are not a physical certification.
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: NonZeroU64::new(
                    frequency
                        .get()
                        .checked_sub(scenario.rate_error_hertz)
                        .unwrap(),
                )
                .unwrap(),
                maximum_hertz: NonZeroU64::new(
                    frequency
                        .get()
                        .checked_add(scenario.rate_error_hertz)
                        .unwrap(),
                )
                .unwrap(),
                count_error: 1,
                valid: 0..=limit,
            },
        )
    }
    .unwrap();
    let config = FundConfig {
        opens: clock.deadline(start),
        shuts: clock.deadline(start + 4 * frequency.get()),
        quota: QUOTA,
        ceiling: CEILING,
        stop: STOP,
    };
    let sign = unsafe { (&mut *(&raw mut SIGN)).write(Sign::new(clock)) };
    let records = unsafe { &mut *(&raw mut PERIODS) };
    let owner = unsafe { Fund::new(timer, timing, config, sign, records) }.unwrap();
    let owner = unsafe { (&mut *(&raw mut FUND)).write(owner) };
    unsafe { (&raw mut EXECUTION).write(Some(execution)) };
    execution.attach_fund(owner).unwrap();

    let period = execution.funded_period(owner).unwrap();
    let unit = unsafe { execution.create_funded(owner, scenario.work, scenario.span) }.unwrap();
    let admission = execution.submit(unit).unwrap();
    let first = execution.enter_funded(owner, sign).unwrap().unwrap();
    assert_eq!(first.unit(), unit);
    assert_eq!(first.admission(), admission);
    assert_eq!(execution.pending_leave(), Ok(Some(first)));
    assert_eq!(execution.lifecycle(unit), Ok(Lifecycle::Live));
    assert_eq!(execution.vacate(first), Err(Error::Unsupported));
    assert_eq!(execution.pending_leave(), Ok(Some(first)));
    assert_eq!(INTERRUPTS.load(Ordering::Acquire), 1);
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    let charged = execution.vacate_funded(owner, first).unwrap();
    assert_eq!(charged.period, period);
    assert_eq!(charged.occupancy, first);
    assert_eq!(charged.spent, charged.evidence.maximum);
    assert!(charged.evidence.maximum <= CEILING);
    assert_eq!(charged.free + charged.spent, QUOTA);
    assert_eq!(charged.excess, Duration::ZERO);

    FINISH.store(1, Ordering::Release);
    let second = execution.enter_funded(owner, sign).unwrap().unwrap();
    assert_ne!(second, first);
    assert_eq!(second.unit(), unit);
    assert_eq!(second.admission(), admission);
    assert_eq!(execution.pending_leave(), Ok(Some(second)));
    assert_eq!(execution.lifecycle(unit), Ok(Lifecycle::Live));
    assert!(execution.vacate_funded(owner, first).is_err());
    assert_eq!(execution.pending_leave(), Ok(Some(second)));
    let charged_again = execution.vacate_funded(owner, second).unwrap();
    assert_eq!(charged_again.period, period);
    assert_eq!(charged_again.occupancy, second);
    assert_eq!(
        charged_again.spent,
        charged.spent + charged_again.evidence.maximum
    );
    assert!(charged_again.evidence.maximum <= CEILING);
    assert_eq!(charged_again.free + charged_again.spent, QUOTA);
    assert_eq!(charged_again.excess, Duration::ZERO);
    assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
    assert_eq!(execution.pending_leave(), Ok(None));
    execution.finish_end(unit).unwrap();
    assert_eq!(execution.reap(unit), Ok(End::Returned { value: RETURNED }));

    // Normal return does not erase the original live absolute comparison. Wait
    // for its actual receipt while the Fund is Idle, then settle recheck.
    loop {
        let progress = execution
            .service_funded_deadlines(owner, sign, NonZeroUsize::MIN)
            .unwrap();
        match progress {
            DeadlineProgress::Idle => break,
            DeadlineProgress::Recheck => (),
            DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => {
                unsafe { (scenario.wait_receipt)(INTERRUPTS.as_ptr(), limit) };
            }
        }
        assert!(clock.sample().unwrap().count() < limit);
    }
    assert_eq!(INTERRUPTS.load(Ordering::Acquire), 2);
    assert_eq!(execution.enter_funded(owner, sign).unwrap(), None);
    write(scenario.marker);
    (scenario.complete)()
}

pub(super) fn work(current: &mut Current, span: unsafe extern "C" fn(*const u8, u64)) -> u64 {
    assert_eq!(ENTRIES.fetch_add(1, Ordering::Relaxed), 0);
    let original = current.occupancy().unwrap();
    unsafe { span(FINISH.as_ptr(), LIMIT.load(Ordering::Relaxed)) };
    assert_ne!(current.occupancy().unwrap(), original);
    RETURNED
}
