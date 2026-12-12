//! Pure Sign deadlines through the original RISC-V supervisor timer.

use core::{
    hint::{black_box, spin_loop},
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::park::{self as handoff, DeadlineError, DeadlineProgress};
use limen_server::cross::participation;

use {
    limen_server::{
        basis::{
            room::{AdmissionId, Occupancy},
            sign::Sign,
            unit::{End, Lifecycle, UnitId},
        },
        entry::boot::Boot,
    },
    metal::{
        boot::treaty::write,
        firmware::treaty::sbi::TimerService,
        interrupt::{
            riscv64::internal::{
                ipi::Receiver,
                timer::{Failure, Timer},
            },
            treaty::{AbsoluteTimer, TimerEffect},
        },
    },
};

#[path = "deadline_stack.rs"]
mod deadline_stack;
#[path = "native_stop.rs"]
mod native_stop;
#[path = "../../metal/interrupt/riscv64/internal/timer/reception.rs"]
mod reception;
#[path = "riscv_timer.rs"]
mod setup;
#[path = "tick_deadline/mod.rs"]
mod tick_deadline;
#[path = "wait_material.rs"]
mod wait_material;
use wait_material::copy as copy_material;

use setup::{Prepared, check_comparison, clear_inherited, counter, execution};

static mut SIGN: MaybeUninit<Sign<'static, 2, Occupancy>> = MaybeUninit::uninit();
static EARLY: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);

const EARLY_END: u64 = 1;
const LATE_END: u64 = 2;
const BUDGET: NonZeroUsize = NonZeroUsize::MIN;

struct Parked {
    unit: UnitId,
    admission: AdmissionId,
    leave: Occupancy,
}

pub fn check(boot: Boot<'_>, firmware_timer: Option<TimerService>, complete: fn() -> !) -> ! {
    wait_material::prepare(&boot);
    setup::run(
        boot,
        Some(deadline_stack::supply),
        firmware_timer,
        schedule,
        complete,
    )
}

fn tick_sources() -> (
    &'static metal::chrono::treaty::Clock,
    &'static tick_deadline::LocalSign,
) {
    (counter().clock(), unsafe {
        (&*(&raw const SIGN)).assume_init_ref()
    })
}

fn schedule(
    Prepared {
        mut timer,
        direct,
        complete,
    }: Prepared,
) -> ! {
    let clock = counter().clock();
    let sign = unsafe { (&mut *(&raw mut SIGN)).write(Sign::new(clock)) };
    reception::install();

    let execution = execution();
    participation::attach(&execution.room, &execution.dispatchers)
        .expect("actual Room participation");
    let mut software = unsafe { Receiver::admit(clock.processor()) }.unwrap();
    software.open().unwrap();
    assert_eq!(software.pending(), Ok(false));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Unsupported)
    );
    // The timer-only Hook covers no software IRQ, and no software notification
    // was issued while this line was open with global IRQ delivery masked.
    unsafe { software.shut() }.unwrap();
    let hertz = clock.frequency().get();
    let later = clock.sample().unwrap().count() + 2 * hertz;
    LATE.store(later, Relaxed);
    let late = park(execution, wait_late);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        late.leave,
    )
    .expect("late machine leave");
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    assert_eq!(
        service(execution, sign, &mut timer),
        DeadlineProgress::Armed
    );
    check_comparison(&timer, Some(later), direct);

    let earlier = clock.sample().unwrap().count() + hertz / 4;
    assert!(earlier < later);
    EARLY.store(earlier, Relaxed);
    let early = park(execution, wait_early);
    assert_eq!(
        service(execution, sign, &mut timer),
        DeadlineProgress::Armed
    );
    check_comparison(&timer, Some(earlier), direct);

    while timer.counter().unwrap() < earlier {
        spin_loop();
    }
    assert_eq!(
        service(execution, sign, &mut timer),
        DeadlineProgress::AwaitInterrupt
    );
    check_comparison(&timer, Some(earlier), direct);
    reception::receive(&mut timer, later);
    assert_eq!(timer.pending_effect(), Ok(Some(TimerEffect::Clearing)));
    assert_eq!(
        service_once(execution, sign, &mut timer),
        DeadlineProgress::Recheck,
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(early.leave)));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(OccupancyError::Busy)
    );
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        early.leave,
    )
    .expect("early machine leave");
    assert_eq!(
        service(execution, sign, &mut timer),
        DeadlineProgress::Armed
    );
    check_comparison(&timer, Some(later), direct);
    finish(execution, early, EARLY_END);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );

    reception::receive(&mut timer, later + hertz);
    assert_eq!(timer.pending_effect(), Ok(Some(TimerEffect::Clearing)));
    assert_eq!(service(execution, sign, &mut timer), DeadlineProgress::Idle);
    check_comparison(&timer, None, direct);
    assert_eq!(timer.pending(), Ok(false));
    finish(execution, late, LATE_END);
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    write("PASS sign-deadline armed=2 advanced=1 irq=2 resumed=2 leaves=4 route=");
    write(if direct { "sstc\n" } else { "sbi-time\n" });
    tick_deadline::check(
        execution,
        clock,
        (
            |current| {
                let clock = counter().clock();
                wait(
                    current,
                    clock.sample().unwrap().count() + clock.frequency().get(),
                    LATE_END,
                )
            },
            LATE_END,
        ),
        &mut timer,
        |timer, set| match tick_deadline::service(execution, set, sign, timer) {
            Err(DeadlineError::Timer(Failure::Busy))
                if timer.pending_effect() == Ok(Some(TimerEffect::Clearing)) =>
            {
                DeadlineProgress::Recheck
            }
            result => result.unwrap(),
        },
        |timer| reception::receive(timer, timer.counter().unwrap() + 4 * hertz),
        |timer, set, deadline| tick_deadline::schedule(execution, set, timer, deadline).unwrap(),
        |timer| match tick_deadline::copy::service(execution, sign, timer) {
            Err(DeadlineError::Timer(Failure::Busy))
                if timer.pending_effect() == Ok(Some(TimerEffect::Clearing)) =>
            {
                DeadlineProgress::Recheck
            }
            result => result.unwrap(),
        },
        |timer| match tick_deadline::multiple::service(execution, sign, timer) {
            Err(DeadlineError::Timer(Failure::Busy))
                if timer.pending_effect() == Ok(Some(TimerEffect::Clearing)) =>
            {
                DeadlineProgress::Recheck
            }
            result => result.unwrap(),
        },
        |timer| match tick_deadline::wide::service(execution, sign, timer) {
            Err(DeadlineError::Timer(Failure::Busy))
                if timer.pending_effect() == Ok(Some(TimerEffect::Clearing)) =>
            {
                DeadlineProgress::Recheck
            }
            result => result.unwrap(),
        },
    );
    if direct {
        native_stop::check(execution, &mut timer);
    }
    wait_material::finish();
    deadline_stack::report();
    complete()
}

fn service(
    execution: &Resident,
    sign: &Sign<'_, 2, Occupancy>,
    timer: &mut Timer<'_>,
) -> DeadlineProgress {
    let limit = timer.counter().unwrap() + counter().clock().frequency().get();
    loop {
        let progress = service_once(execution, sign, timer);
        if progress != DeadlineProgress::Recheck {
            return progress;
        }
        assert!(
            timer.counter().unwrap() < limit,
            "deadline service did not settle"
        );
        spin_loop();
    }
}

fn service_once(
    execution: &Resident,
    sign: &Sign<'_, 2, Occupancy>,
    timer: &mut Timer<'_>,
) -> DeadlineProgress {
    // The dispatcher retains the comparator and its masked typed reception
    // exclusively for this Sign, even while native clearing still drains.
    match unsafe {
        handoff::service_deadlines(&execution.room, &execution.dispatchers, sign, timer, BUDGET)
    } {
        Err(DeadlineError::Timer(Failure::Busy))
            if timer.pending_effect() == Ok(Some(TimerEffect::Clearing)) =>
        {
            DeadlineProgress::Recheck
        }
        result => result.expect("real deadline service"),
    }
}

fn park(execution: &'static Resident, entry: fn(&mut Current) -> u64) -> Parked {
    let unit = unsafe { limen_server::cross::founding::create(&execution.units, entry) }
        .expect("fixed-local Kernel Unit");
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let leave = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("parked Kernel Unit");
    assert_eq!(leave.unit(), unit);
    assert_eq!(leave.admission(), admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    Parked {
        unit,
        admission,
        leave,
    }
}

fn finish(execution: &'static Resident, parked: Parked, value: u64) {
    let returned = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("resumed original Unit");
    assert_eq!(returned.unit(), parked.unit);
    assert_eq!(returned.admission(), parked.admission);
    assert_eq!(returned.processor(), parked.leave.processor());
    assert_ne!(returned, parked.leave);
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            parked.leave
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(returned)));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        returned,
    )
    .expect("native return leave");
    ending::finish_end(&execution.units, &execution.room, parked.unit).unwrap();
    assert_eq!(
        execution.units.reap(parked.unit),
        Ok(End::Returned { value })
    );
}

fn wait_early(current: &mut Current) -> u64 {
    wait(current, EARLY.load(Relaxed), EARLY_END)
}

fn wait_late(current: &mut Current) -> u64 {
    wait(current, LATE.load(Relaxed), LATE_END)
}

fn wait(current: &mut Current, count: u64, value: u64) -> u64 {
    let clock = counter().clock();
    let sign = unsafe { (&*(&raw const SIGN)).assume_init_ref() };
    assert_eq!(current.processor(), clock.processor());
    assert!(clock.sample().unwrap().count() < count);
    let original = black_box(value);
    let address = core::ptr::from_ref(black_box(&original)).addr();
    // The resident dispatcher services this exact Sign on a native timer
    // whose typed reception stays installed across both continuations.
    unsafe { current.wait_until(sign, clock.deadline(count)) }.expect("real deadline wait");
    assert!(clock.sample().unwrap().count() >= count);
    assert_eq!(core::ptr::from_ref(black_box(&original)).addr(), address);
    black_box(original)
}
