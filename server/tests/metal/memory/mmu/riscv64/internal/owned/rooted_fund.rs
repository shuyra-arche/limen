//! One real fixed-local Fund remains on the original installed shared root.

use core::{
    arch::{asm, naked_asm},
    cell::UnsafeCell,
    hint::{black_box, spin_loop},
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Release},
    },
    time::Duration,
};

use guest::execution::Resident;
use {
    limen_server::{
        basis::{
            cage::{CageStorage, CloseProgress},
            material::table::CellPage,
            room::{FundId, Occupancy, PeriodSettlement},
            sign::Sign,
            unit::{End, Lifecycle},
        },
        cross::{
            admission,
            continuation::{Current, ending},
            founding::{create_funded_in_deck, create_funded_user_local},
            occupancy::charge::{
                self,
                entry::enter_funded,
                settlement::{vacate_funded, vacate_funded_with_sign},
            },
            park::{self, DeadlineProgress, deadline::service_funded_deadlines},
            participation::{self, funded},
        },
    },
    metal::{
        boot::treaty::write,
        chrono::treaty::{Clock, LocalTiming, StopBounds, TimingBounds},
        interrupt::treaty::{StopFailure, StopSource, StopTimer},
        memory::mmu::internal::{QualifiedRoot, SharedInstallation, riscv64::context::Context},
    },
    metal_riscv64::interrupt::timer::{Failure, Timer},
};

use super::{shared::Peer, shared_stop, smp};

type OriginalTimer = (Timer<'static>, &'static Clock);
struct LocalTimer(UnsafeCell<Option<OriginalTimer>>);
// Only the original peer publishes and then consumes this exact timer.
unsafe impl Sync for LocalTimer {}
static SOURCE: LocalTimer = LocalTimer(UnsafeCell::new(None));

pub(super) fn retain_timer(current: &Current, timer: Timer<'static>, clock: &'static Clock) {
    assert_eq!(current.processor(), smp::peer());
    let position = unsafe { &mut *SOURCE.0.get() };
    assert!(position.replace((timer, clock)).is_none());
}

static RELEASE: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicUsize = AtomicUsize::new(0);
static NATIVE_ROOT: AtomicUsize = AtomicUsize::new(0);
const TOCK_DELAY: Duration = Duration::from_millis(250);
static WAIT_COUNT: AtomicUsize = AtomicUsize::new(0);
static WAIT_RETURNED: AtomicUsize = AtomicUsize::new(0);
type OriginalSign = (&'static Clock, Sign<'static, 1, Occupancy>);
static mut SIGN: MaybeUninit<OriginalSign> = MaybeUninit::uninit();

unsafe extern "C" {
    static limen_rooted_fund_span_start: u8;
    static limen_rooted_fund_span_end: u8;
}

#[unsafe(naked)]
unsafe extern "C" fn spend(_ready: *const usize) -> u64 {
    naked_asm!(
        ".global limen_rooted_fund_span_start",
        "limen_rooted_fund_span_start:",
        "csrsi sstatus, 2",
        "2: ld t0, 0(a0)",
        "beqz t0, 2b",
        "fence r, rw",
        "csrci sstatus, 2",
        ".global limen_rooted_fund_span_end",
        "limen_rooted_fund_span_end:",
        "li a0, 0x734",
        "ret",
    );
}

fn work(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), smp::peer());
    assert_eq!(
        Context::current().unwrap().bits() as usize,
        NATIVE_ROOT.load(Acquire)
    );
    STARTED.fetch_add(1, Release);
    let result = unsafe { spend(RELEASE.as_ptr()) };
    assert_eq!(
        Context::current().unwrap().bits() as usize,
        NATIVE_ROOT.load(Acquire)
    );
    // The original installed root and Unit stack remain live across this
    // ordinary cooperative wait; unlike the earlier stop, this exits with
    // a deferred deadline registration and no timer frame on the Unit.
    let (clock, sign) = unsafe { (&*(&raw const SIGN)).assume_init_ref() };
    let target = clock.sample().unwrap().after(TOCK_DELAY).unwrap();
    let count = clock.count_for(target).unwrap();
    let wrong = Sign::<1, Occupancy>::new(clock);
    assert_eq!(
        unsafe { current.wait_until(&wrong, target) },
        Err(park::Error::Timing)
    );
    let stack_mark = black_box([result; 4]);
    let original = black_box(stack_mark.as_ptr().addr());
    WAIT_COUNT.store(count as usize, Release);
    unsafe { current.wait_until(sign, target) }.unwrap();
    assert_eq!(black_box(stack_mark.as_ptr().addr()), original);
    assert_eq!(black_box(stack_mark), [0x734; 4]);
    assert!(clock.sample().unwrap().count() >= count);
    assert_eq!(
        Context::current().unwrap().bits() as usize,
        NATIVE_ROOT.load(Acquire)
    );
    WAIT_RETURNED.fetch_add(1, Release);
    result
}

#[inline(never)]
pub(super) fn check(
    execution: &'static Resident,
    input: &Peer,
    origin: &mut SharedInstallation<'_, '_, '_>,
    target: charge::entry::verification::Target,
) -> QualifiedRoot<CellPage> {
    let root = Context::current().unwrap();
    assert_ne!(root, Context::BARE);
    NATIVE_ROOT.store(root.bits() as usize, Release);
    let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
    let ordinary = room.local_participation(set).unwrap();
    assert_eq!(room.begin_detach(ordinary), Ok(None));
    room.detach(set, ordinary).unwrap();
    shared_stop::funded_receiver(execution);

    let (timer, clock) = unsafe { (&mut *SOURCE.0.get()).take().unwrap() };
    static mut TIMER: MaybeUninit<StopSource<Timer<'static>>> = MaybeUninit::uninit();
    static mut PERIODS: [Option<PeriodSettlement>; 1] = [None];
    let timer = unsafe { (&mut *(&raw mut TIMER)).write(StopSource::new(timer)) };
    let original: &'static OriginalSign =
        unsafe { (&mut *(&raw mut SIGN)).write((clock, Sign::new(clock))) };
    let sign = &original.1;
    let start = clock.sample().unwrap();
    let quota = Duration::from_millis(800);
    let ceiling = Duration::from_millis(260);
    // A pending stop on T includes restoring K before we can settle.
    // Reserve that tail inside the same ceiling even when QEMU harts
    // share a host CPU. The comparison still follows the original meter.
    let stop_tail = Duration::from_millis(160);
    // Reserve wall time for the unused occupancy, two denied preparations,
    // three kernel entries and the Tock wait. The last entry still needs
    // its full Start and stop margins. The charged quota stays independent.
    let width = 6 * ceiling + TOCK_DELAY;
    let limit = start.after(width).unwrap();
    let hertz = clock.frequency();
    // Same virtual counter proof style as the existing native Fund fixture.
    // These test values confer no bound for other profiles or silicon.
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: hertz,
                maximum_hertz: hertz,
                count_error: 1,
                valid: 0..=start.count() + 3 * hertz.get(),
            },
        )
    }
    .unwrap();
    let prepared = unsafe {
        funded::PreparedFund::new(
            timer,
            timing,
            funded::FundConfig {
                opens: clock.deadline(start.count()),
                shuts: limit,
                quota,
                ceiling,
                stop: StopBounds {
                    elapsed: stop_tail,
                    charged: stop_tail,
                    start: Duration::from_millis(20),
                },
            },
            sign,
            &mut *(&raw mut PERIODS),
        )
    }
    .unwrap();
    let fund = unsafe { funded::attach_fund_in_deck(room, set, prepared, input.binding) }.unwrap();
    let span = (&raw const limen_rooted_fund_span_start).addr()
        ..(&raw const limen_rooted_fund_span_end).addr();
    let unit = unsafe {
        create_funded_in_deck(units, room, fund, work, span, input.binding, input.permit)
    }
    .unwrap();
    admission::submit(units, room, unit).unwrap();
    let period = room.funded_period(set, fund).unwrap();
    let unused = charge::entry::verification::expire_before_start(
        units,
        room,
        set,
        execution.terminal,
        fund,
        sign,
    );
    assert_eq!((unused.period, unused.occupancy.unit()), (period, unit));
    assert_eq!(unused.spent, Duration::ZERO);
    assert_eq!(unused.excess, Duration::ZERO);
    assert_eq!(unused.free, quota);
    assert_eq!(STARTED.load(Acquire), 0);

    let until = clock.sample().unwrap().count() + hertz.get() / 2;
    assert_eq!(
        service(execution, fund, sign, clock, until),
        DeadlineProgress::AwaitInterrupt
    );
    receive_idle(until);
    assert_eq!(
        service(execution, fund, sign, clock, until),
        DeadlineProgress::Idle
    );
    use charge::entry::verification::{Exhaustion, Target, deny_after_root_switch};
    let Target {
        root: pool,
        native,
        witness,
        kernel_word,
        address,
    } = target;
    let (paid, returned) = unsafe {
        deny_after_root_switch(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            origin,
            Target {
                root: pool,
                native,
                witness,
                kernel_word,
                address,
            },
            Exhaustion::NearDeadline,
        )
    };
    assert_eq!(
        paid.excess,
        Duration::ZERO,
        "near-deadline preparation measured {:?} with {:?} free and ceiling {ceiling:?}",
        paid.evidence.maximum,
        unused.free,
    );
    assert_eq!((paid.period, paid.occupancy.unit()), (period, unit));
    assert_ne!(paid.occupancy, unused.occupancy);
    assert_eq!(paid.occupancy.admission(), unused.occupancy.admission());
    assert_eq!(paid.spent, paid.evidence.maximum);
    assert!(paid.spent > Duration::ZERO);
    assert_eq!(paid.free + paid.spent, quota);
    assert_eq!(STARTED.load(Acquire), 0);
    assert_eq!(Context::current(), Some(root));

    let until = clock.sample().unwrap().count() + hertz.get() / 2;
    loop {
        match service(execution, fund, sign, clock, until) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::AwaitInterrupt => receive_idle(until),
            other => panic!("unexpected comparison following paid preparation: {other:?}"),
        }
    }
    let before_expiry = shared_stop::FUND_INTERRUPTS.load(Acquire);
    let (expired, returned) = unsafe {
        deny_after_root_switch(
            units,
            room,
            set,
            execution.terminal,
            fund,
            sign,
            origin,
            Target {
                root: returned,
                native,
                witness,
                kernel_word,
                address,
            },
            Exhaustion::PendingOnTarget,
        )
    };
    assert_eq!(
        expired.excess,
        Duration::ZERO,
        "pending-on-target preparation measured {:?} with {:?} free and ceiling {ceiling:?}",
        expired.evidence.maximum,
        paid.free,
    );
    assert_eq!((expired.period, expired.occupancy.unit()), (period, unit));
    assert_eq!(expired.occupancy.admission(), paid.occupancy.admission());
    assert_ne!(expired.occupancy, paid.occupancy);
    assert_eq!(expired.spent, paid.spent + expired.evidence.maximum);
    assert_eq!(expired.free + expired.spent, quota);
    assert_eq!(STARTED.load(Acquire), 0);
    assert_eq!(Context::current(), Some(root));
    let until = clock.sample().unwrap().count() + hertz.get() / 2;
    assert_eq!(
        service(execution, fund, sign, clock, until),
        DeadlineProgress::AwaitInterrupt
    );
    receive_idle(until);
    assert_eq!(
        service(execution, fund, sign, clock, until),
        DeadlineProgress::Idle
    );
    let idle_interrupts = shared_stop::FUND_INTERRUPTS.load(Acquire);
    assert_eq!(idle_interrupts, before_expiry + 1);
    write(
        "PASS rooted-fund-target-expiry original-stip-on-t=1 restore-before-leave=1 irq-on-k=1 no-unit-entry=1\n",
    );

    let enter = |stage: &str, free: Duration| {
        let before = clock.sample().unwrap().elapsed_since(start).unwrap();
        enter_funded(units, room, set, execution.terminal, fund, sign)
            .unwrap_or_else(|error| {
                let after = clock.sample().unwrap().elapsed_since(start).unwrap();
                panic!(
                    "Fund {stage} at {before:?}..{after:?} of {width:?} with {free:?} free of {quota:?}, ceiling {ceiling:?}: {error:?}"
                );
            })
            .unwrap()
    };
    let first = enter("initial entry", expired.free);
    assert_eq!(first.unit(), unit);
    assert_eq!(first.admission(), unused.occupancy.admission());
    assert_ne!(first, unused.occupancy);
    assert_ne!(first, paid.occupancy);
    assert_ne!(first, expired.occupancy);
    assert_eq!(
        vacate_funded(units, room, set, fund, unused.occupancy),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );
    assert_eq!(set.pending_leave().unwrap(), Some(first));
    assert_eq!(Context::current(), Some(root));
    assert_eq!(STARTED.load(Acquire), 1);
    assert_eq!(
        shared_stop::FUND_INTERRUPTS.load(Acquire),
        idle_interrupts + 1
    );
    let first_meter = vacate_funded(units, room, set, fund, first).unwrap();
    assert_eq!(first_meter.excess, Duration::ZERO);
    assert_eq!((first_meter.period, first_meter.occupancy), (period, first));
    assert!(first_meter.evidence.maximum > Duration::ZERO);
    assert_eq!(first_meter.free + first_meter.spent, quota);
    assert_eq!(
        first_meter.spent,
        expired.spent + first_meter.evidence.maximum
    );
    assert_eq!(
        vacate_funded(units, room, set, fund, first),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));

    RELEASE.store(1, Release);
    let second = enter("resume after stop", first_meter.free);
    assert_eq!(second.unit(), unit);
    assert_ne!(second, first);
    assert_eq!(set.pending_leave().unwrap(), Some(second));
    assert_eq!(Context::current(), Some(root));
    assert_eq!(STARTED.load(Acquire), 1);
    let count = WAIT_COUNT.load(Acquire) as u64;
    assert!(clock.sample().unwrap().count() < count);
    assert_eq!(WAIT_RETURNED.load(Acquire), 0);
    assert_eq!(
        vacate_funded(units, room, set, fund, second),
        Err(charge::FundError::Execution(charge::Reason::Unsupported))
    );
    let wrong = Sign::<1, Occupancy>::new(clock);
    assert_eq!(
        vacate_funded_with_sign(units, room, set, fund, second, &wrong),
        Err(charge::FundError::Execution(charge::Reason::Timing))
    );
    assert_eq!(set.pending_leave().unwrap(), Some(second));
    let second_meter = vacate_funded_with_sign(units, room, set, fund, second, sign).unwrap();
    assert_eq!(second_meter.excess, Duration::ZERO);
    assert_eq!(
        (second_meter.period, second_meter.occupancy),
        (period, second)
    );
    assert!(second_meter.evidence.maximum > Duration::ZERO);
    assert_eq!(
        second_meter.spent,
        first_meter.spent + second_meter.evidence.maximum
    );
    assert_eq!(second_meter.free + second_meter.spent, quota);
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(
        vacate_funded_with_sign(units, room, set, fund, second, sign),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    );
    // The stopped occupancy leaves its own earlier budget comparison.
    // Service may see it before or after expiry. In either order it must
    // stay installed until its physical interrupt, without releasing Tock.
    let until = count + hertz.get() / 4;
    let budget = comparison();
    assert!(budget < count);
    let mut progress = service(execution, fund, sign, clock, until);
    if progress == DeadlineProgress::Armed {
        assert_eq!(comparison(), budget);
        smp::await_condition(
            || clock.sample().unwrap().count() >= budget,
            "the original Fund reaches its budget comparison",
        );
        progress = service(execution, fund, sign, clock, until);
    }
    assert_eq!(progress, DeadlineProgress::AwaitInterrupt);
    assert_eq!(comparison(), budget);
    let now = clock.sample().unwrap().count();
    assert!(
        budget <= now && now < count,
        "budget={budget} now={now} Tock={count}"
    );
    receive_idle(count);
    assert!(clock.sample().unwrap().count() < count);
    assert_eq!(WAIT_RETURNED.load(Acquire), 0);

    assert_eq!(
        service(execution, fund, sign, clock, until),
        DeadlineProgress::Armed
    );
    assert_eq!(comparison(), count);
    assert!(matches!(
        enter_funded(units, room, set, execution.terminal, fund, sign),
        Ok(None) | Err(charge::FundError::Execution(charge::Reason::Busy))
    ));
    assert_eq!(WAIT_RETURNED.load(Acquire), 0);
    assert_eq!(comparison(), count);
    receive_idle(until);
    assert!(clock.sample().unwrap().count() >= count);
    assert_eq!(
        service(execution, fund, sign, clock, until),
        DeadlineProgress::Idle
    );
    assert_eq!(WAIT_RETURNED.load(Acquire), 0);
    write("PASS rooted-fund-early budget-irq=1 still-waiting=1 exact-tock-irq=1\n");
    let third = enter("resume after Tock", second_meter.free);
    assert_eq!(third.unit(), unit);
    assert_eq!(third.admission(), second.admission());
    assert_ne!(third, second);
    assert_eq!(set.pending_leave().unwrap(), Some(third));
    assert_eq!(STARTED.load(Acquire), 1);
    assert_eq!(WAIT_RETURNED.load(Acquire), 1);
    let third_meter = vacate_funded(units, room, set, fund, third).unwrap();
    assert_eq!(third_meter.excess, Duration::ZERO);
    assert_eq!((third_meter.period, third_meter.occupancy), (period, third));
    assert!(third_meter.evidence.maximum > Duration::ZERO);
    assert_eq!(
        third_meter.spent,
        second_meter.spent + third_meter.evidence.maximum
    );
    assert_eq!(third_meter.free + third_meter.spent, quota);
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x734 }));

    funded::begin_fund_detach(room, fund).unwrap();
    smp::await_condition(
        || clock.sample().unwrap().elapsed_since(start).unwrap() >= width,
        "formal-root Fund reaches the original finite period",
    );
    let closed = funded::advance_funded_period(room, set, fund, period).unwrap();
    assert_eq!(closed.excess, Duration::ZERO);
    assert_eq!(closed.spent, third_meter.spent);
    let until = clock.sample().unwrap().count() + hertz.get();
    loop {
        match service(execution, fund, sign, clock, until) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::AwaitInterrupt => receive_idle(until),
            other => panic!("unexpected original Sign service: {other:?}"),
        }
        assert!(
            clock.sample().unwrap().count() < until,
            "rooted Fund comparison still owns a native effect"
        );
    }
    let original_supply = funded::detach_fund(room, set, fund, sign).unwrap();
    check_funded_user(execution, input, clock, sign, original_supply.comparator);
    participation::attach_in(room, set, input.binding).unwrap();
    assert!(matches!(
        funded::detach_fund(room, set, fund, sign),
        Err(charge::FundError::Execution(charge::Reason::Gone))
    ));
    assert_eq!(Context::current(), Some(root));
    write(
        "PASS rooted RV64 Fund: original Sstc stop, same resumed frame, exact native Meter and Charge\n",
    );
    write(
        "PASS rooted RV64 Tock: exact Sign, original comparator deadline, charged Leave and original continuation\n",
    );
    write(
        "PASS rooted RV64 Unused: real Armed expiry, no Start, exact once-only refund and fresh occupancy\n",
    );
    write(
        "PASS RV64 cross-root Fund preparation: original Meter spans K-T-K, denied Entry is paid, K restored before Leave\n",
    );
    returned
}

#[inline(never)]
fn check_funded_user(
    execution: &'static Resident,
    input: &Peer,
    clock: &'static Clock,
    sign: &'static Sign<'static, 1, Occupancy>,
    timer: &'static mut dyn StopTimer<Failure = StopFailure>,
) {
    static CAGE: CageStorage = CageStorage::new();
    static mut PERIODS: [Option<PeriodSettlement>; 1] = [None];
    let now = clock.sample().unwrap();
    let hz = clock.frequency();
    let timing = unsafe {
        LocalTiming::admit(
            clock,
            TimingBounds {
                minimum_hertz: hz,
                maximum_hertz: hz,
                count_error: 1,
                valid: 0..=now.count() + 3 * hz.get(),
            },
        )
    }
    .unwrap();
    let quota = Duration::from_millis(800);
    let prepared = unsafe {
        funded::PreparedFund::new(
            timer,
            timing,
            funded::FundConfig {
                opens: clock.deadline(now.count()),
                shuts: now.after(Duration::from_millis(1400)).unwrap(),
                quota,
                ceiling: Duration::from_millis(260),
                stop: StopBounds {
                    elapsed: Duration::from_millis(120),
                    charged: Duration::from_millis(120),
                    start: Duration::from_millis(20),
                },
            },
            sign,
            &mut *(&raw mut PERIODS),
        )
    }
    .unwrap();
    let (units, room, set) = (&execution.units, &execution.room, &execution.dispatchers);
    let fund = unsafe { funded::attach_fund_in_deck(room, set, prepared, input.binding) }.unwrap();
    let root = Context::current().unwrap();
    let cage = CAGE.create().unwrap();
    let phase = super::user::published_doorbell_phase();
    phase.store(0, Release);
    let unit = unsafe {
        create_funded_user_local(
            units,
            room,
            fund,
            super::user::published_doorbell_image(),
            input.binding,
            input.permit,
            cage.reference(),
        )
    }
    .unwrap();
    admission::submit(units, room, unit).unwrap();
    let period = room.funded_period(set, fund).unwrap();
    let before = shared_stop::FUND_INTERRUPTS.load(Acquire);
    let mut previous: Option<Occupancy> = None;
    let mut spent = Duration::ZERO;
    // Each wait is unbounded in U. Only after its native budget stop has
    // produced a settled Charge does the dispatcher allow it to proceed.
    for (wanted, release, interrupted) in [(1, 2, true), (2, 5, false), (6, 7, true), (7, 7, false)]
    {
        let occupied = enter_funded(units, room, set, execution.terminal, fund, sign)
            .unwrap_or_else(|error| {
                let elapsed = clock.sample().and_then(|sample| sample.elapsed_since(now));
                panic!("funded User entry {wanted} failed {error:?}, elapsed {elapsed:?}");
            })
            .expect("admitted funded User");
        assert_eq!(occupied.unit(), unit);
        assert_eq!(occupied.processor(), smp::peer());
        assert_eq!(phase.load(Acquire), wanted);
        assert_eq!(Context::current(), Some(root));
        assert_eq!(set.pending_leave(), Ok(Some(occupied)));
        assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
        if let Some(old) = previous {
            assert_ne!(old, occupied);
            assert_eq!(old.admission(), occupied.admission());
            assert_eq!(
                vacate_funded(units, room, set, fund, old),
                Err(charge::FundError::Execution(charge::Reason::Gone))
            );
        }
        let paid = vacate_funded(units, room, set, fund, occupied).unwrap();
        assert_eq!((paid.period, paid.occupancy), (period, occupied));
        assert_eq!(paid.spent, spent + paid.evidence.maximum);
        assert_eq!(paid.free + paid.spent, quota);
        assert_eq!(paid.excess, Duration::ZERO);
        if interrupted {
            assert!(paid.evidence.minimum > Duration::from_millis(80));
            // No supervisor timer capture may substitute for the U capture.
            assert_eq!(shared_stop::FUND_INTERRUPTS.load(Acquire), before);
            assert_eq!(comparison(), u64::MAX);
        }
        previous = Some(occupied);
        spent = paid.spent;
        assert_eq!(set.pending_leave(), Ok(None));
        phase.store(release, Release);
    }
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x751 }));
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(super::Fast).unwrap() == CloseProgress::Retired));
    funded::begin_fund_detach(room, fund).unwrap();
    let until = clock.sample().unwrap().count() + hz.get();
    loop {
        match service(execution, fund, sign, clock, until) {
            DeadlineProgress::Idle => break,
            DeadlineProgress::AwaitInterrupt => receive_idle(until),
            other => panic!("Funded User left an unsettled comparison: {other:?}"),
        }
    }
    funded::detach_fund(room, set, fund, sign).unwrap();
    write(
        "PASS funded User8004: original Sstc stopped two U windows, fresh Charges resumed the same frame, native Yield and Exit settled\n",
    );
}

fn comparison() -> u64 {
    let count: u64;
    unsafe { asm!("csrr {}, 0x14d", out(reg) count, options(nostack, nomem)) };
    count
}

pub(super) fn service(
    execution: &Resident,
    fund: FundId,
    sign: &Sign<'_, 1, Occupancy>,
    clock: &Clock,
    until: u64,
) -> DeadlineProgress {
    loop {
        match service_funded_deadlines(
            &execution.room,
            &execution.dispatchers,
            fund,
            sign,
            NonZeroUsize::MIN,
        ) {
            Ok(DeadlineProgress::Recheck) => {}
            Err(charge::FundError::Timer(error))
                if error.native::<Failure>() == Some(Failure::Busy) => {}
            other => return other.unwrap(),
        }
        assert!(clock.sample().unwrap().count() < until);
        spin_loop();
    }
}

pub(super) fn receive_idle(until: u64) {
    let previous = shared_stop::FUND_INTERRUPTS.load(Acquire);
    // Only an expired original Fund comparison is admitted in this idle
    // window. Keep the Rust dispatcher and timer borrows out of the window.
    unsafe {
        asm!(
            "csrsi sstatus, 2",
            "2: ld t0, 0({interrupts})",
            "bne t0, {previous}, 3f",
            "rdtime t1",
            "bltu t1, {until}, 2b",
            "3: csrci sstatus, 2",
            interrupts = in(reg) shared_stop::FUND_INTERRUPTS.as_ptr(),
            previous = in(reg) previous,
            until = in(reg) until,
            out("t0") _,
            out("t1") _,
            options(nostack),
        );
    }
    assert_eq!(shared_stop::FUND_INTERRUPTS.load(Acquire), previous + 1);
}
