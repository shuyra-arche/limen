//! A real timer stop of a discardable native Kernel Unit instruction span.

use core::{
    arch::{asm, naked_asm},
    ptr,
    sync::atomic::{AtomicPtr, AtomicU8, AtomicUsize, Ordering::Relaxed},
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

use {
    limen_server::basis::{
        room::Occupancy,
        unit::{End, Lifecycle},
    },
    metal::{
        boot::treaty::write,
        interrupt::treaty::{AbsoluteTimer, TimerReceipt},
    },
    metal_riscv64::interrupt::timer::Timer,
};

use super::{check_comparison, clear_inherited, counter, execution, reception};

#[path = "preemption/mod.rs"]
mod preemption;

const OUTSIDE: u8 = 1;
const STALE: u8 = 2;
const STOP: u8 = 3;
const RETURNED: u64 = 11;

static MODE: AtomicU8 = AtomicU8::new(0);
static STACK: AtomicUsize = AtomicUsize::new(0);
static CAPTURED: AtomicPtr<bool> = AtomicPtr::new(ptr::null_mut());
static mut EXPECTED: Option<Occupancy> = None;

pub(super) fn check(execution: &'static Resident, timer: &mut Timer<'_>) {
    let mut previous = None;
    for mode in [OUTSIDE, STALE, STOP, OUTSIDE] {
        MODE.store(mode, Relaxed);
        let unit =
            unsafe { limen_server::cross::founding::create(&execution.units, work) }.unwrap();
        let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
        let target = counter()
            .clock()
            .sample()
            .unwrap()
            .after(Duration::from_millis(20))
            .unwrap();
        timer.arm_at(target).unwrap();
        let leave = reception::capture(
            timer,
            Some(|_, receipt| after_receipt(receipt)),
            |captured| {
                CAPTURED.store(captured.as_ptr(), Relaxed);
                occupancy_entry::enter(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal,
                )
                .unwrap()
                .unwrap()
            },
        );
        CAPTURED.store(ptr::null_mut(), Relaxed);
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
        let status: usize;
        unsafe { asm!("csrr {}, sstatus", out(reg) status, options(nostack, nomem)) }
        assert_eq!(status & 2, 0);

        if let Some(previous) = previous {
            assert_ne!(leave, previous);
            assert_ne!(leave.unit(), previous.unit());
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
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        ending::finish_end(&execution.units, &execution.room, unit).unwrap();
        assert_eq!(
            execution.units.reap(unit),
            Ok(if mode == STOP {
                End::Cancelled
            } else {
                End::Returned { value: RETURNED }
            })
        );
        assert_eq!(
            occupancy_leave::vacate(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                leave
            ),
            Err(OccupancyError::Gone)
        );
        clear_inherited(counter(), timer);
        check_comparison(timer, None, true);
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
    write("PASS native-stop outside=2 stale=1 cancelled=1 vacate=4 reused=1\n");
    let span =
        (&raw const limen_test_discard_begin).addr()..(&raw const limen_test_discard_end).addr();
    check_recovery(execution, timer, span.clone());
    preemption::check(
        execution,
        span,
        (&raw const limen_test_discard_enabled).addr(),
        |dispatch| {
            let target = counter()
                .clock()
                .sample()
                .unwrap()
                .after(Duration::from_millis(20))
                .unwrap();
            preemption::schedule(execution, timer, target);
            let leave = reception::capture(timer, Some(preemption_receipt), |_| dispatch());
            clear_inherited(counter(), timer);
            check_comparison(timer, None, true);
            leave
        },
    );
    write(
        "PASS riscv64-kernel-preemption timer=1 missed-tick-rearmed=1 fifo=1 resumed=1 cooperative-yield=1\n",
    );
}

// The first timer leaves a native frame inside the loop. Only the second
// expiry releases it, after the dispatcher has rejected the shorter span.
static RECOVERY_WAIT: AtomicU8 = AtomicU8::new(1);

fn recoverable(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    unsafe { (&raw mut EXPECTED).write(Some(original)) };
    preemption_wait(&RECOVERY_WAIT);
    let resumed = current.occupancy().unwrap();
    assert_eq!(original.processor(), resumed.processor());
    assert_eq!(original.admission(), resumed.admission());
    assert_ne!(original, resumed);

    // The second switch saves an ordinary call inside the resumed stack.
    // Replaying the old IRQ frame would return here under the wrong occupancy.
    current.yield_now().unwrap();
    let last = current.occupancy().unwrap();
    assert_eq!(last.processor(), original.processor());
    assert_eq!(last.admission(), original.admission());
    assert_ne!(last, resumed);
    RETURNED
}

fn check_recovery(
    execution: &'static Resident,
    timer: &mut Timer<'_>,
    span: core::ops::Range<usize>,
) {
    let unit =
        unsafe { limen_server::cross::founding::create(&execution.units, recoverable) }.unwrap();
    let admitted = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let enter = |range| unsafe {
        occupancy_entry::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            range,
        )
    };
    let vacate = |leave| {
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
    };
    let arm = |timer: &mut Timer<'_>| {
        let target = counter()
            .clock()
            .sample()
            .unwrap()
            .after(Duration::from_millis(20))
            .unwrap();
        timer.arm_at(target).unwrap();
    };

    MODE.store(STOP, Relaxed);
    arm(timer);
    let stopped = reception::capture(timer, Some(|_, receipt| after_receipt(receipt)), |_| {
        enter(span.clone()).unwrap().unwrap()
    });
    assert_eq!((stopped.unit(), stopped.admission()), (unit, admitted));
    let (_, local) = execution.dispatchers.resident_dispatcher().unwrap();
    assert!(local.stopped().unwrap().suspended());
    vacate(stopped);
    clear_inherited(counter(), timer);

    arm(timer);
    let resumed = reception::capture(timer, Some(|_, _| RECOVERY_WAIT.store(0, Relaxed)), |_| {
        // Every possible interrupted PC is at or beyond the enable instruction's end.
        let prefix = span.start..(&raw const limen_test_discard_enabled).addr();
        assert!(!prefix.is_empty());
        assert_eq!(enter(prefix), Err(OccupancyError::Unsupported));
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        enter(span).unwrap().unwrap()
    });
    assert_eq!((resumed.unit(), resumed.admission()), (unit, admitted));
    assert_ne!(resumed, stopped);
    assert!(local.stopped().unwrap().cooperative());
    vacate(resumed);
    clear_inherited(counter(), timer);

    // There is no new stop coverage. Only the cooperative save can enter.
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    let last = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!((last.unit(), last.admission()), (unit, admitted));
    assert_ne!(last, resumed);
    assert_ne!(last, stopped);
    assert!(local.stopped().unwrap().cooperative());
    vacate(last);
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURNED })
    );
}

fn preemption_receipt(timer: &mut Timer<'_>, receipt: TimerReceipt<'_>) {
    preemption::receipt(execution(), receipt, |receipt, delay, wait| {
        timer.retry_interrupt(receipt, delay, wait).is_ok()
    });
}

fn wait_outside(gate: &AtomicU8) {
    unsafe {
        asm!(
            "csrsi sstatus, 2",
            "2: lbu t0, 0({gate})",
            "bnez t0, 2b",
            "csrci sstatus, 2",
            gate = in(reg) gate.as_ptr(),
            out("t0") _,
            options(nostack),
        )
    };
}

fn preemption_wait(gate: &AtomicU8) {
    assert_eq!(unsafe { wait_for_change(gate.as_ptr(), 1) }, 0);
}

fn after_receipt(receipt: TimerReceipt<'_>) {
    let execution = execution();
    let occupancy = unsafe { (&raw const EXPECTED).read() }.unwrap();
    assert_eq!(
        execution.dispatchers.request_stop(receipt, occupancy),
        match MODE.load(Relaxed) {
            OUTSIDE => Err(metal::processor::treaty::DispatchError::Unsupported),
            STALE => Err(metal::processor::treaty::DispatchError::Gone),
            STOP => Ok(()),
            _ => unreachable!(),
        }
    );
}

unsafe extern "C" {
    static limen_test_discard_begin: u8;
    static limen_test_discard_enabled: u8;
    static limen_test_discard_end: u8;
}

fn work(current: &mut Current) -> u64 {
    let stack: usize;
    unsafe { asm!("mv {}, sp", out(reg) stack, options(nostack, nomem)) };
    let previous = STACK.swap(stack, Relaxed);
    assert!(previous == 0 || previous == stack);
    let code =
        (&raw const limen_test_discard_begin).addr()..(&raw const limen_test_discard_end).addr();
    // All live Unit frames own plain values and no cleanup in this native
    // span. The only unfinished timer effect belongs to the dispatcher.
    let occupancy = unsafe { current.allow_stop_in(code) }.unwrap();
    let mode = MODE.load(Relaxed);
    if mode != STALE {
        unsafe { (&raw mut EXPECTED).write(Some(occupancy)) };
    }
    let captured = CAPTURED.load(Relaxed);
    assert!(!captured.is_null());
    if mode == OUTSIDE {
        unsafe {
            asm!(
                "csrsi sstatus, 2",
                "2: lbu t0, 0({captured})",
                "beqz t0, 2b",
                "csrci sstatus, 2",
                captured = in(reg) captured,
                out("t0") _,
                options(nostack),
            );
        }
    } else {
        assert_eq!(unsafe { wait_for_change(captured.cast(), 0) }, 0);
        assert_ne!(mode, STOP, "stopped Unit resumed in its original frame");
    }
    RETURNED
}

#[unsafe(naked)]
unsafe extern "C" fn wait_for_change(byte: *const u8, previous: u8) -> usize {
    naked_asm!(
        // Seed both volatile and preserved registers with values specific to
        // this gate. The IRQ may return in place or via a suspended Unit.
        r#"
        addi sp, sp, -144
        sd ra, 0(sp)
        sd gp, 8(sp)
        sd tp, 16(sp)
        sd a0, 24(sp)
        sd a1, 32(sp)
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11
        sd s\i, 40+8*\i(sp)
        .endr
        .irp r,6,7,8,9,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        addi x\r, a0, \r
        .endr
        "#,
        ".global limen_test_discard_begin",
        "limen_test_discard_begin:",
        "csrsi sstatus, 2",
        ".global limen_test_discard_enabled",
        "limen_test_discard_enabled:",
        "2: lbu t0, 0(a0)",
        "beq t0, a1, 2b",
        "csrci sstatus, 2",
        ".global limen_test_discard_end",
        "limen_test_discard_end:",
        // t0 alone was scratch in the loop. Check the live values before
        // restoring the caller's ABI and returning the first bad register.
        r#"
        ld t0, 24(sp)
        bne a0, t0, 3f
        li a0, 11
        ld t0, 32(sp)
        bne a1, t0, 4f
        li a0, 1
        ld t0, 0(sp)
        bne ra, t0, 4f
        li a0, 3
        ld t0, 8(sp)
        bne gp, t0, 4f
        li a0, 4
        ld t0, 16(sp)
        bne tp, t0, 4f
        .irp r,6,7,8,9,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        li a0, \r
        ld t0, 24(sp)
        addi t0, t0, \r
        bne x\r, t0, 4f
        .endr
        li a0, 0
        j 4f
        3: li a0, 10
        4:
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11
        ld s\i, 40+8*\i(sp)
        .endr
        ld tp, 16(sp)
        ld gp, 8(sp)
        ld ra, 0(sp)
        addi sp, sp, 144
        ret
        "#,
    );
}
