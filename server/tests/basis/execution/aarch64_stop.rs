//! Exercise terminal native return through the actual virtual timer and GIC.

use core::{
    arch::{asm, naked_asm},
    ptr,
    sync::atomic::{AtomicPtr, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed},
    time::Duration,
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::Error as OccupancyError;

use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;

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

#[path = "preemption/mod.rs"]
mod preemption;

const OUTSIDE: u8 = 1;
const STALE: u8 = 2;
const STOP: u8 = 3;
const RETURNED: u64 = 11;

static MODE: AtomicU8 = AtomicU8::new(0);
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
        let unit =
            unsafe { limen_server::cross::founding::create(&execution.units, work) }.unwrap();
        let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
        let start = clock.sample().unwrap();
        LIMIT.store(start.count() + clock.frequency().get(), Relaxed);
        timer
            .arm_at(start.after(Duration::from_millis(20)).unwrap())
            .unwrap();
        let before = ordinary_state();
        let leave = reception::capture(timer, Some(after_receipt), |captured| {
            CAPTURED.store(captured.as_ptr(), Relaxed);
            occupancy_entry::enter(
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
            occupancy_entry::enter(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal
            ),
            Err(OccupancyError::Busy)
        );
        assert!(timer.confirmed_deadline().unwrap().is_none());
        assert!(timer.pending_effect().unwrap().is_none());
        assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));
        if let Some(previous) = previous {
            assert_ne!(leave, previous);
            assert_eq!(
                occupancy_leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    previous
                ),
                Err(OccupancyError::Gone)
            );
        }
        previous = Some(leave);
        unsafe { (&raw mut EXPECTED).write(Some(leave)) };
        assert_eq!(
            execution.units.lifecycle(unit),
            Ok(if mode == STOP {
                Lifecycle::Living
            } else {
                Lifecycle::Ending
            })
        );
        assert_eq!(
            ending::finish_end(&execution.units, &execution.room, unit),
            Err(EndingError::Busy)
        );
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
        ending::finish_end(&execution.units, &execution.room, unit).unwrap();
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
            occupancy_leave::vacate(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                leave
            ),
            Err(OccupancyError::Gone)
        );
    }
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    write("PASS arm-native-stop outside=2 stale=1 cancelled=1 vacate=4 reused=1\n");
    check_recovery(execution, clock, timer);
    preemption::check(
        execution,
        recovery_span(),
        (&raw const limen_test_arm_recover_enabled).addr(),
        |dispatch| {
            let start = clock.sample().unwrap();
            LIMIT.store(start.count() + 5 * clock.frequency().get(), Relaxed);
            let deadline = start.after(Duration::from_millis(20)).unwrap();
            preemption::schedule(execution, timer, deadline);
            let leave = reception::capture(timer, Some(preemption_receipt), |_| dispatch());
            assert!(timer.confirmed_deadline().unwrap().is_none());
            assert_eq!(unsafe { timer.settle_idle() }, Ok(ReminderProgress::Idle));
            leave
        },
    );
    write(
        "PASS arm-kernel-preemption timer=1 missed-tick-rearmed=1 fifo=1 resumed=1 cooperative-yield=1\n",
    );
}

fn preemption_receipt(timer: &mut LocalTimer<'_, '_, 'static>, receipt: TimerReceipt<'_>) {
    preemption::receipt(
        unsafe { (&raw const EXECUTION).read() }.unwrap(),
        receipt,
        |receipt, delay, wait| timer.retry_interrupt(receipt, delay, wait).is_ok(),
    );
}

fn wait_outside(gate: &AtomicU8) {
    unsafe {
        asm!(
            "msr daifclr, #2",
            "isb",
            "2: ldarb w8, [{gate}]",
            "cbnz w8, 2b",
            "msr daifset, #2",
            "isb",
            gate = in(reg) gate.as_ptr(),
            out("x8") _,
            options(nostack),
        )
    };
}

fn preemption_wait(gate: &AtomicU8) {
    unsafe { recoverable(gate.as_ptr(), 0, LIMIT.load(Relaxed)) };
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

fn after_receipt(_: &mut LocalTimer<'_, '_, 'static>, receipt: TimerReceipt<'_>) {
    let execution = unsafe { (&raw const EXECUTION).read() }.unwrap();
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
static INTERLEAVED: AtomicU8 = AtomicU8::new(0);

unsafe extern "C" {
    static limen_test_arm_recover_begin: u8;
    static limen_test_arm_recover_enabled: u8;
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
    let unit = unsafe { limen_server::cross::founding::create(&execution.units, recoverable_work) }
        .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let peer =
        unsafe { limen_server::cross::founding::create(&execution.units, interloper) }.unwrap();
    let peer_admission = admission::submit(&execution.units, &execution.room, peer).unwrap();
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
                occupancy_entry::enter(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal
                ),
                Err(OccupancyError::Unsupported)
            );
            let wrong = (&raw const limen_test_arm_discard_begin).addr()
                ..(&raw const limen_test_arm_discard_end).addr();
            assert_eq!(
                unsafe {
                    occupancy_entry::enter_recoverable(
                        &execution.units,
                        &execution.room,
                        &execution.dispatchers,
                        execution.terminal,
                        wrong,
                    )
                },
                Err(OccupancyError::Unsupported)
            );
            assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
            assert_eq!(
                occupancy_leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    prior
                ),
                Err(OccupancyError::Gone)
            );
        }
        RESUME.store(stage, Relaxed);
        let before = ordinary_state();
        let after = if stage < 2 {
            Some(after_receipt as fn(&mut LocalTimer<'_, '_, 'static>, TimerReceipt<'_>))
        } else {
            None
        };
        let leave = reception::capture(timer, after, |returned| {
            let leave = unsafe {
                occupancy_entry::enter_recoverable(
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
                occupancy_leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    prior
                ),
                Err(OccupancyError::Gone)
            );
        }
        assert_eq!(
            ending::finish_end(&execution.units, &execution.room, unit),
            Err(EndingError::Busy)
        );
        assert_eq!(
            execution.units.lifecycle(unit),
            Ok(if stage < 2 {
                Lifecycle::Living
            } else {
                Lifecycle::Ending
            })
        );
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        if stage == 0 {
            // A's native frame remains suspended while Room runs the next
            // FIFO Ready Unit. A must resume only after B has actually left.
            let peer_leave = occupancy_entry::enter(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
            )
            .unwrap()
            .unwrap();
            assert_eq!(peer_leave.unit(), peer);
            assert_eq!(peer_leave.admission(), peer_admission);
            assert_eq!(INTERLEAVED.load(Relaxed), 1);
            assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
            occupancy_leave::vacate(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                peer_leave,
            )
            .unwrap();
            ending::finish_end(&execution.units, &execution.room, peer).unwrap();
            assert_eq!(execution.units.reap(peer), Ok(End::Returned { value: 23 }));
        }
        previous = Some(leave);
    }
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    write("PASS arm-native-recovery stopped=2 resumed=2 leaves=3 interleaved=1 registers=1\n");
}

fn interloper(current: &mut Current) -> u64 {
    assert!(current.occupancy().is_ok());
    assert_eq!(INTERLEAVED.fetch_add(1, Relaxed), 0);
    23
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
        ".global limen_test_arm_recover_enabled",
        "limen_test_arm_recover_enabled:",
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
