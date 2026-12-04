//! Exercise terminal native return through the actual virtual timer and GIC.

use core::{
    arch::{asm, naked_asm},
    ptr,
    sync::atomic::{
        AtomicBool, AtomicPtr, AtomicU8, AtomicU64, AtomicUsize, Ordering, Ordering::Relaxed,
    },
    time::Duration,
};
use guest::execution::Resident;
use limen_server::cross::execution::{self as handoff, Current, Error};

use limen_server::{
    basis::{
        room::Occupancy,
        unit::{End, Lifecycle},
    },
    metal::{
        chrono::treaty::Clock,
        interrupt::{
            aarch64::internal::timer::LocalTimer,
            treaty::{AbsoluteTimer, ReminderProgress, StopTimer, TimerReceipt},
        },
        platform::boot::treaty::write,
    },
};

use super::reception;

const OUTSIDE: u8 = 1;
const STALE: u8 = 2;
const STOP: u8 = 3;
const RETURNED: u64 = 11;
const PREEMPT: u8 = 4;

static MODE: AtomicU8 = AtomicU8::new(0);
static PREEMPTED: AtomicBool = AtomicBool::new(false);
static B_RAN: AtomicBool = AtomicBool::new(false);
static A_ENTRIES: AtomicU8 = AtomicU8::new(0);
static STACK: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(0);
static CAPTURED: AtomicPtr<bool> = AtomicPtr::new(ptr::null_mut());
static mut EXPECTED: Option<Occupancy> = None;
static mut EXECUTION: Option<&'static Resident> = None;

pub(super) fn check(
    execution: &'static Resident,
    clock: &Clock,
    timer: &mut LocalTimer<'_, '_, 'static>,
) {
    unsafe { (&raw mut EXECUTION).write(Some(execution)) };
    let mut previous = None;
    for mode in [OUTSIDE, STALE, STOP, OUTSIDE] {
        MODE.store(mode, Relaxed);
        let unit = unsafe { handoff::create(&execution.units, work) }.unwrap();
        let admission = handoff::submit(&execution.units, &execution.room, unit).unwrap();
        let start = clock.sample().unwrap();
        LIMIT.store(start.count() + clock.frequency().get(), Relaxed);
        timer
            .arm_at(start.after(Duration::from_millis(20)).unwrap())
            .unwrap();
        let before = ordinary_state();
        let leave = reception::capture(timer, Some(after_receipt), |captured| {
            CAPTURED.store(captured.as_ptr(), Relaxed);
            handoff::enter(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
            )
            .unwrap()
            .unwrap()
        });
        CAPTURED.store(ptr::null_mut(), Relaxed);
        assert_eq!(ordinary_state(), before);
        assert_eq!(before.1 & 0x3c0, 0x3c0);
        assert_eq!(leave.unit(), unit);
        assert_eq!(leave.admission(), admission);
        assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
        assert_eq!(
            handoff::enter(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal
            ),
            Err(Error::Busy)
        );
        assert!(timer.confirmed_deadline().unwrap().is_none());
        assert!(timer.pending_effect().unwrap().is_none());
        assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));
        if let Some(previous) = previous {
            assert_ne!(leave, previous);
            assert_eq!(
                handoff::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    previous
                ),
                Err(Error::Gone)
            );
        }
        previous = Some(leave);
        unsafe { (&raw mut EXPECTED).write(Some(leave)) };
        assert_eq!(
            execution.units.lifecycle(unit),
            Ok(if mode == STOP {
                Lifecycle::Live
            } else {
                Lifecycle::Ending
            })
        );
        assert_eq!(
            handoff::finish_end(&execution.units, &execution.room, unit),
            Err(Error::Busy)
        );
        handoff::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
        handoff::finish_end(&execution.units, &execution.room, unit).unwrap();
        assert_eq!(
            execution.units.reap(unit),
            Ok(if mode == STOP {
                End::Cancelled
            } else {
                End::Returned { value: RETURNED }
            })
        );
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        assert_eq!(
            handoff::vacate(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                leave
            ),
            Err(Error::Gone)
        );
    }
    assert_eq!(
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    write("PASS arm-native-stop outside=2 stale=1 cancelled=1 vacate=4 reused=1\n");
    check_recovery(execution, clock, timer);
}

fn check_preemption(
    execution: &'static Resident,
    clock: &Clock,
    timer: &mut LocalTimer<'_, '_, 'static>,
) {
    PREEMPTED.store(false, Relaxed);
    B_RAN.store(false, Relaxed);
    A_ENTRIES.store(0, Relaxed);

    let a = unsafe { handoff::create(&execution.units, preempted_a) }.unwrap();
    let b = unsafe { handoff::create(&execution.units, preempted_b) }.unwrap();
    handoff::submit(&execution.units, &execution.room, a).unwrap();
    handoff::submit(&execution.units, &execution.room, b).unwrap();

    let target = clock
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    assert!(matches!(
        unsafe { timer.settle_idle() },
        Ok(ReminderProgress::Armed | ReminderProgress::AwaitInterrupt)
    ));
    MODE.store(PREEMPT, Relaxed);
    let interrupted = reception::capture(timer, Some(after_receipt), |_| {
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .expect("timer preempted the first Unit")
    });
    MODE.store(0, Relaxed);
    assert_eq!(interrupted.unit(), a);
    assert!(PREEMPTED.load(Ordering::Acquire));
    assert!(timer.confirmed_deadline().unwrap().is_none());
    assert!(timer.pending_effect().unwrap().is_none());
    assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));

    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        interrupted,
    )
    .unwrap();
    let b_leave = handoff::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("B runs before A resumes");
    assert_eq!(b_leave.unit(), b);
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        b_leave,
    )
    .unwrap();
    handoff::finish_end(&execution.units, &execution.room, b).unwrap();
    assert_eq!(execution.units.reap(b), Ok(End::Returned { value: 0xb }));

    let a_return = handoff::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("A resumes its original native frame");
    assert_eq!(a_return.unit(), a);
    assert!(B_RAN.load(Ordering::Acquire));
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        a_return,
    )
    .unwrap();
    handoff::finish_end(&execution.units, &execution.room, a).unwrap();
    assert_eq!(execution.units.reap(a), Ok(End::Returned { value: 0xa }));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    write("PASS arm-kernel-preemption timer=1 fifo=1 resumed=1 cooperative-api=retained\n");
}

fn preempted_a(_: &mut Current) -> u64 {
    assert_eq!(A_ENTRIES.fetch_add(1, Relaxed), 0);
    unsafe {
        asm!("msr daifclr, #2", "isb", options(nostack));
    }
    while !PREEMPTED.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    unsafe {
        asm!("msr daifset, #2", "isb", options(nostack));
    }
    assert!(B_RAN.load(Ordering::Acquire));
    0xa
}

fn preempted_b(_: &mut Current) -> u64 {
    assert!(!B_RAN.swap(true, Ordering::AcqRel));
    0xb
}

#[inline(never)]
fn ordinary_state() -> (usize, usize, u64, u64) {
    let (stack, mask, fpcr, fpsr);
    unsafe {
        asm!(
            "mov {}, sp", "mrs {}, DAIF", "mrs {}, FPCR", "mrs {}, FPSR",
            out(reg) stack, out(reg) mask, out(reg) fpcr, out(reg) fpsr,
            options(nostack, nomem, preserves_flags),
        );
    }
    (stack, mask, fpcr, fpsr)
}

fn after_receipt(receipt: TimerReceipt<'_>) {
    let execution = unsafe { (&raw const EXECUTION).read() }.unwrap();
    if MODE.load(Relaxed) == PREEMPT {
        assert_eq!(execution.dispatchers.request_preempt(receipt), Ok(true));
        PREEMPTED.store(true, Ordering::Release);
        return;
    }
    let occupancy = unsafe { (&raw const EXPECTED).read() }.unwrap();
    assert_eq!(
        execution.dispatchers.request_stop(receipt, occupancy),
        match MODE.load(Relaxed) {
            OUTSIDE => Err(limen_server::metal::processor::treaty::DispatchError::Unsupported),
            STALE => Err(limen_server::metal::processor::treaty::DispatchError::Gone),
            STOP => Ok(()),
            _ => unreachable!(),
        }
    );
}

unsafe extern "C" {
    static limen_test_arm_discard_begin: u8;
    static limen_test_arm_discard_end: u8;
}

fn work(current: &mut Current) -> u64 {
    let (stack, _, fpcr, _) = ordinary_state();
    let previous = STACK.swap(stack, Relaxed);
    assert!(previous == 0 || previous == stack);
    let code = (&raw const limen_test_arm_discard_begin).addr()
        ..(&raw const limen_test_arm_discard_end).addr();
    let occupancy = unsafe { current.allow_stop_in(code) }.unwrap();
    let mode = MODE.load(Relaxed);
    if mode != STALE {
        unsafe { (&raw mut EXPECTED).write(Some(occupancy)) };
    }
    // Make the abandoned Unit's floating-point control observably different
    // from the suspended dispatcher. Both are valid base FP/SIMD profiles.
    unsafe {
        asm!(
            "msr FPCR, {}", "msr FPSR, {}", "isb",
            in(reg) fpcr ^ (1 << 22),
            in(reg) 1u64 << 27,
            options(nostack, preserves_flags),
        );
    }
    let captured = CAPTURED.load(Relaxed);
    assert!(!captured.is_null());
    let until = LIMIT.load(Relaxed);
    if mode == OUTSIDE {
        unsafe {
            asm!(
                "msr daifclr, #2", "isb",
                "2: ldarb w8, [{captured}]",
                "cbnz w8, 3f",
                "mrs x8, CNTVCT_EL0",
                "cmp x8, {until}",
                "b.lo 2b",
                "3: msr daifset, #2", "isb",
                captured = in(reg) captured,
                until = in(reg) until,
                out("x8") _,
                options(nostack),
            );
        }
    } else {
        unsafe { discardable(captured, until) };
        assert_ne!(mode, STOP, "stopped Unit resumed");
    }
    RETURNED
}

#[unsafe(naked)]
unsafe extern "C" fn discardable(captured: *const bool, until: u64) {
    naked_asm!(
        ".global limen_test_arm_discard_begin",
        "limen_test_arm_discard_begin:",
        "msr daifclr, #2",
        "isb",
        "2: ldarb w8, [x0]",
        "cbnz w8, 3f",
        "mrs x8, CNTVCT_EL0",
        "cmp x8, x1",
        "b.lo 2b",
        "3: msr daifset, #2",
        "isb",
        ".global limen_test_arm_discard_end",
        "limen_test_arm_discard_end:",
        "ret",
    );
}

static RESUME: AtomicU8 = AtomicU8::new(0);
static STAGES: AtomicU8 = AtomicU8::new(0);
static ENTRIES: AtomicU8 = AtomicU8::new(0);

unsafe extern "C" {
    static limen_test_arm_recover_begin: u8;
    static limen_test_arm_recover_end: u8;
}

fn recovery_span() -> core::ops::Range<usize> {
    (&raw const limen_test_arm_recover_begin).addr()..(&raw const limen_test_arm_recover_end).addr()
}

fn check_recovery(
    execution: &'static Resident,
    clock: &Clock,
    timer: &mut LocalTimer<'_, '_, 'static>,
) {
    MODE.store(STOP, Relaxed);
    let unit = unsafe { handoff::create(&execution.units, recoverable_work) }.unwrap();
    let admission = handoff::submit(&execution.units, &execution.room, unit).unwrap();
    LIMIT.store(
        clock.sample().unwrap().count() + 5 * clock.frequency().get(),
        Relaxed,
    );
    let mut previous = None;
    for stage in 0..3 {
        let start = clock.sample().unwrap();
        timer
            .arm_at(start.after(Duration::from_millis(120)).unwrap())
            .unwrap();
        assert!(matches!(
            unsafe { timer.settle_idle() },
            Ok(ReminderProgress::Armed | ReminderProgress::AwaitInterrupt)
        ));
        assert!(timer.confirmed_deadline().unwrap().is_some());
        if let Some(prior) = previous {
            // A retained frame cannot be entered by the ordinary ABI path,
            // or by a newly supplied interval excluding its actual PC.
            assert_eq!(
                handoff::enter(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal
                ),
                Err(Error::Unsupported)
            );
            let wrong = (&raw const limen_test_arm_discard_begin).addr()
                ..(&raw const limen_test_arm_discard_end).addr();
            assert_eq!(
                unsafe {
                    handoff::enter_recoverable(
                        &execution.units,
                        &execution.room,
                        &execution.dispatchers,
                        execution.terminal,
                        wrong,
                    )
                },
                Err(Error::Unsupported)
            );
            assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
            assert_eq!(
                handoff::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    prior
                ),
                Err(Error::Gone)
            );
        }
        RESUME.store(stage, Relaxed);
        let before = ordinary_state();
        let after = if stage < 2 {
            Some(after_receipt as for<'frame> fn(TimerReceipt<'frame>))
        } else {
            None
        };
        let leave = reception::capture(timer, after, |returned| {
            let leave = unsafe {
                handoff::enter_recoverable(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal,
                    recovery_span(),
                )
            }
            .unwrap()
            .unwrap();
            if stage == 2 {
                // The final native comparison still belongs to the dispatcher
                // even though the Unit returned before it expired.
                reception::wait(returned, LIMIT.load(Relaxed));
            }
            leave
        });
        assert_eq!(ordinary_state(), before);
        assert_eq!(leave.unit(), unit);
        assert_eq!(leave.admission(), admission);
        assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
        assert_eq!(ENTRIES.load(Relaxed), 1);
        assert_eq!(STAGES.load(Relaxed), stage);
        assert!(timer.confirmed_deadline().unwrap().is_none());
        assert!(timer.pending_effect().unwrap().is_none());
        assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));
        if let Some(prior) = previous {
            assert_ne!(prior, leave);
            assert_eq!(
                handoff::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    prior
                ),
                Err(Error::Gone)
            );
        }
        assert_eq!(
            handoff::finish_end(&execution.units, &execution.room, unit),
            Err(Error::Busy)
        );
        assert_eq!(
            execution.units.lifecycle(unit),
            Ok(if stage < 2 {
                Lifecycle::Live
            } else {
                Lifecycle::Ending
            })
        );
        handoff::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        previous = Some(leave);
    }
    handoff::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    write("PASS arm-native-recovery stopped=2 resumed=2 leaves=3 registers=1\n");
    check_preemption(execution, clock, timer);
}

fn recoverable_work(current: &mut Current) -> u64 {
    assert_eq!(ENTRIES.fetch_add(1, Relaxed), 0);
    let (stack, _, fpcr, _) = ordinary_state();
    let fpcr = fpcr ^ (1 << 22);
    let fpsr = 1u64 << 27;
    unsafe {
        asm!(
            "msr FPCR, {}", "msr FPSR, {}", "isb",
            in(reg) fpcr, in(reg) fpsr, options(nostack, preserves_flags),
        );
    }
    let mut previous = None;
    for stage in 1..=2 {
        let occupancy = current.occupancy().unwrap();
        assert_ne!(previous, Some(occupancy));
        previous = Some(occupancy);
        unsafe { (&raw mut EXPECTED).write(Some(occupancy)) };
        unsafe { recoverable(RESUME.as_ptr(), stage, LIMIT.load(Relaxed)) };
        let (restored, mask, control, status) = ordinary_state();
        assert_eq!(restored, stack);
        assert_eq!(mask & 0x3c0, 0x3c0);
        assert_eq!((control, status), (fpcr, fpsr));
        assert_ne!(current.occupancy().unwrap(), occupancy);
        assert_eq!(STAGES.fetch_add(1, Relaxed), stage - 1);
    }
    RETURNED
}

/// The loop does not alter NZCV while waiting. Caller-saved registers and
/// both halves of Q0/Q31 must survive the asynchronous frame restore.
#[unsafe(naked)]
unsafe extern "C" fn recoverable(gate: *const u8, stage: u8, until: u64) {
    naked_asm!(
        "mov x9, #0x1234",
        "mov x16, #0xabcd",
        "movi v0.16b, #0x5a",
        "movi v31.16b, #0xa5",
        "cmp xzr, xzr",
        ".global limen_test_arm_recover_begin",
        "limen_test_arm_recover_begin:",
        "msr daifclr, #2",
        "isb",
        "2: ldarb w8, [x0]",
        "eor w8, w8, w1",
        "cbz w8, 3f",
        "mrs x8, CNTVCT_EL0",
        "sub x8, x2, x8",
        "tbz x8, #63, 2b",
        "b 4f",
        "3: msr daifset, #2",
        "isb",
        ".global limen_test_arm_recover_end",
        "limen_test_arm_recover_end:",
        "mrs x8, NZCV",
        "mov x10, #0x60000000",
        "cmp x8, x10",
        "b.ne 4f",
        "mov x10, #0x1234",
        "cmp x9, x10",
        "b.ne 4f",
        "mov x10, #0xabcd",
        "cmp x16, x10",
        "b.ne 4f",
        "movi v1.16b, #0x5a",
        "umov x10, v1.d[0]",
        "umov x8, v0.d[0]",
        "cmp x8, x10",
        "b.ne 4f",
        "umov x8, v0.d[1]",
        "cmp x8, x10",
        "b.ne 4f",
        "movi v1.16b, #0xa5",
        "umov x10, v1.d[0]",
        "umov x8, v31.d[0]",
        "cmp x8, x10",
        "b.ne 4f",
        "umov x8, v31.d[1]",
        "cmp x8, x10",
        "b.ne 4f",
        "ret",
        "4: msr daifset, #2",
        "brk #0",
    );
}
