//! Pure Sign deadlines through the original AArch64 virtual timer and GIC PPI.

use core::{arch::asm, hint::black_box, mem::MaybeUninit, num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::execution::{self as handoff, DeadlineProgress};
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use limen_server::{
    basis::{
        room::{AdmissionId, Occupancy},
        sign::Sign,
        unit::{End, Lifecycle, UnitId},
    },
    entry::boot::Boot,
    metal::{
        interrupt::{
            aarch64::{
                gic::reception::{Failure as GicFailure, State as Reception},
                internal::timer::{LocalTimer, ReceptionFailure, VirtualTimer},
            },
            treaty::{AbsoluteTimer, ReminderProgress, StopTimer},
        },
        platform::boot::treaty::write,
    },
};

#[path = "deadline_stack.rs"]
mod deadline_stack;
#[path = "aarch64_stop.rs"]
mod native_stop;
#[path = "../../metal/interrupt/aarch64/gic/native/timer.rs"]
mod reception;
#[path = "aarch64_timer.rs"]
mod setup;
#[path = "../../../benches/metal/machine/stack.rs"]
mod stack;
#[path = "tick_deadline/mod.rs"]
mod tick_deadline;
#[path = "wait_material.rs"]
mod wait_material;
use wait_material::copy as copy_material;

static mut SIGN: MaybeUninit<Sign<'static, 2, Occupancy>> = MaybeUninit::uninit();

const EARLY: Duration = Duration::from_millis(200);
const LATE: Duration = Duration::from_secs(2);
const EARLY_END: u64 = 1;
const LATE_END: u64 = 2;

struct Parked {
    unit: UnitId,
    admission: AdmissionId,
    leave: Occupancy,
}

pub(crate) use wait_material::prepare_uefi;

pub fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    wait_material::prepare(&boot);
    setup::run(boot, Some(deadline_stack::supply), schedule, complete)
}

fn tick_sources() -> (
    &'static limen_server::metal::chrono::treaty::Clock,
    &'static tick_deadline::LocalSign,
) {
    unsafe {
        (
            setup::counter().clock(),
            (&*(&raw const SIGN)).assume_init_ref(),
        )
    }
}

fn schedule(
    setup::Prepared {
        execution,
        counter,
        description,
        mut receiver,
        mut ppi,
        mut distributor,
        control,
        complete,
    }: setup::Prepared,
) -> ! {
    // The same native dispatcher capacity as before; no larger stack or
    // altered timeout. This measures the actual complete deadline scenario.
    let watermark =
        unsafe { stack::Watermark::paint(execution.dispatchers.resident_stack_range().unwrap()) };
    let sign = unsafe { (&mut *(&raw mut SIGN)).write(Sign::new(counter.clock())) };
    reception::install();
    participation::attach(&execution.room, &execution.dispatchers)
        .expect("Room participation on resident stack");

    let late = park(execution, wait_late);
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        late.leave,
    )
    .unwrap();
    receiver.prepare_ppi(&mut ppi).unwrap();
    let comparator = unsafe { VirtualTimer::admit(description, counter, &mut ppi) }.unwrap();
    let mut timer = LocalTimer::bind(comparator, &mut receiver)
        .unwrap_or_else(|(_, _, error)| panic!("original timer route: {error:?}"));
    assert!(core::ptr::eq(timer.clock(), counter.clock()));
    let clock = counter.clock();
    check_pure(execution, sign, clock, &mut timer, late);

    tick_deadline::check(
        execution,
        clock,
        (wait_late, LATE_END),
        &mut timer,
        |timer, set| tick_deadline::service(execution, set, sign, timer).unwrap(),
        |timer| {
            let until = clock.sample().unwrap().count() + 4 * clock.frequency().get();
            reception::receive(timer, until)
        },
        |timer, set, deadline| tick_deadline::schedule(execution, set, timer, deadline).unwrap(),
        |timer| tick_deadline::copy::service(execution, sign, timer).unwrap(),
        |timer| tick_deadline::multiple::service(execution, sign, timer).unwrap(),
        |timer| tick_deadline::wide::service(execution, sign, timer).unwrap(),
    );
    native_stop::check(execution, clock, &mut timer);
    wait_material::finish();
    deadline_stack::report();
    assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));
    drop(timer);
    assert_eq!(receiver.state(), Reception::Empty);

    let mut frame = receiver
        .release()
        .unwrap_or_else(|_| panic!("timer receiver remains live"));
    for _ in 0..4096 {
        match unsafe { frame.retire_ppi(ppi) } {
            Ok(()) => {
                unsafe { distributor.write_u32(0, control).unwrap() };
                watermark.report("sign-deadline-dispatcher");
                write(
                    "PASS arm-sign-deadline armed=2 advanced=1 ppi=2 eoi=2 resumed=2 leaves=4 retired=1\n",
                );
                complete()
            }
            Err((returned, _)) => ppi = returned,
        }
    }
    panic!("original timer PPI still in use");
}

/// This phase owns only its pure deadline candidates. Return its temporary
/// stack frames before the mixed-source and native stop scenarios.
#[inline(never)]
fn check_pure(
    execution: &'static Resident,
    sign: &Sign<'_, 2, Occupancy>,
    clock: &limen_server::metal::chrono::treaty::Clock,
    timer: &mut LocalTimer<'_, '_, 'static>,
    late: Parked,
) {
    // The actual prepared PPI remains the original input when priority
    // masks its delivery. Do not program the comparator on that refusal.
    let target = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(2))
        .unwrap();
    unsafe { asm!("msr ICC_PMR_EL1, {}", "isb", in(reg) 0x10u64, options(nostack)) };
    assert_eq!(
        timer.arm_at(target),
        Err(ReceptionFailure::Receiver(GicFailure::Busy))
    );
    assert!(timer.confirmed_deadline().unwrap().is_none());
    unsafe { asm!("msr ICC_PMR_EL1, {}", "isb", in(reg) 0x80u64, options(nostack)) };
    assert_eq!(service(execution, sign, timer), DeadlineProgress::Armed);
    let later = comparison();
    assert!(timer.confirmed_deadline().unwrap().is_some());

    let early = park(execution, wait_early);
    assert_eq!(service(execution, sign, timer), DeadlineProgress::Armed);
    let earlier = comparison();
    assert!(earlier < later);
    assert!(timer.confirmed_deadline().unwrap().is_some());
    wait_for_ppi(timer);
    assert_eq!(
        service(execution, sign, timer),
        DeadlineProgress::AwaitInterrupt
    );
    assert_eq!(timer.pending(), Ok(true));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(early.leave)));
    reception::receive(timer, later);
    assert!(timer.confirmed_deadline().unwrap().is_none());
    assert!(timer.pending_effect().unwrap().is_none());
    assert_eq!(service(execution, sign, timer), DeadlineProgress::Recheck);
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
    .expect("exact early machine leave");

    // The same resident owner reopens its exact completed PPI while
    // arming the later wait. No destruction or re-admission is required.
    assert_eq!(service(execution, sign, timer), DeadlineProgress::Armed);
    assert_eq!(comparison(), later);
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

    wait_for_ppi(timer);
    assert_eq!(
        service(execution, sign, timer),
        DeadlineProgress::AwaitInterrupt
    );
    assert_eq!(timer.pending(), Ok(true));
    reception::receive(timer, later + clock.frequency().get());
    assert_eq!(service(execution, sign, timer), DeadlineProgress::Idle);
    assert!(timer.confirmed_deadline().unwrap().is_none());
    assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));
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
}

fn wait_for_ppi(timer: &LocalTimer<'_, '_, '_>) {
    // The source remains enabled and physical reception masked across WFI.
    // A pending level wakes WFI without consuming the original IAR claim.
    assert_eq!(timer.pending(), Ok(false));
    loop {
        unsafe { asm!("dsb sy", "wfi", "isb", options(nostack)) };
        if timer.pending().unwrap() {
            return;
        }
    }
}

fn comparison() -> u64 {
    let count;
    unsafe { asm!("mrs {}, CNTV_CVAL_EL0", out(reg) count, options(nostack, nomem)) };
    count
}

fn service(
    execution: &Resident,
    sign: &Sign<'_, 2, Occupancy>,
    timer: &mut LocalTimer<'_, '_, '_>,
) -> DeadlineProgress {
    unsafe {
        handoff::service_deadlines(
            &execution.room,
            &execution.dispatchers,
            sign,
            timer,
            NonZeroUsize::MIN,
        )
    }
    .unwrap()
}

fn park(execution: &'static Resident, entry: fn(&mut Current) -> u64) -> Parked {
    let unit = unsafe { limen_server::cross::founding::create(&execution.units, entry) }.unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let leave = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("parked Unit");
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
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, parked.unit).unwrap();
    assert_eq!(
        execution.units.reap(parked.unit),
        Ok(End::Returned { value })
    );
}

fn wait_early(current: &mut Current) -> u64 {
    wait(current, EARLY, EARLY_END)
}

fn wait_late(current: &mut Current) -> u64 {
    wait(current, LATE, LATE_END)
}

fn wait(current: &mut Current, delay: Duration, value: u64) -> u64 {
    let counter = unsafe { setup::counter() };
    let sign = unsafe { (&*(&raw const SIGN)).assume_init_ref() };
    let clock = counter.clock();
    assert_eq!(current.processor(), clock.processor());
    let start = clock.sample().unwrap();
    let original = black_box(value);
    let address = core::ptr::from_ref(black_box(&original)).addr();
    unsafe { current.wait_until(sign, start.after(delay).unwrap()) }.unwrap();
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= delay);
    assert_eq!(core::ptr::from_ref(black_box(&original)).addr(), address);
    black_box(original)
}
