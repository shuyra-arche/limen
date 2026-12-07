//! Actual one-shot APIC terminal and recoverable native stop.

use core::{
    arch::{asm, naked_asm},
    ops::Range,
    sync::atomic::{AtomicU8, Ordering},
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
        interrupt::treaty::{Reminder, ReminderProgress, TimerReceipt},
        platform::boot::treaty::write,
    },
};

use super::{EXECUTION, RECEPTION, hpet, receive_next};

#[path = "preemption/mod.rs"]
mod preemption;

const PREEMPT: u8 = 4;
const OUTSIDE: u8 = 1;
const STALE: u8 = 2;
const STOP: u8 = 3;
const RETURNED: u64 = 11;

static MODE: AtomicU8 = AtomicU8::new(0);
static GATES: [AtomicU8; 2] = [const { AtomicU8::new(1) }; 2];
static STAGES: AtomicU8 = AtomicU8::new(0);
static ENTRIES: AtomicU8 = AtomicU8::new(0);
static INTERLEAVED: AtomicU8 = AtomicU8::new(0);
static mut EXPECTED: Option<Occupancy> = None;

pub(super) fn on_receipt(receipt: Option<TimerReceipt<'_>>) {
    let mode = MODE.load(Ordering::Relaxed);
    if mode == 0 {
        return;
    }
    let receipt = receipt.expect("actual expired one-shot receipt");
    let execution = unsafe { (&*(&raw const EXECUTION)).assume_init_ref() };
    if mode == PREEMPT {
        preemption::receipt(execution, receipt, |receipt, delay, wait| {
            RECEPTION
                .owner()
                .with_timer(|timer| timer.retry_interrupt(receipt, delay, wait).is_ok())
        });
        return;
    }
    let occupancy = unsafe { (&raw const EXPECTED).read() }.unwrap();
    assert_eq!(
        execution.dispatchers.request_stop(receipt, occupancy),
        match mode {
            OUTSIDE => Err(limen_server::metal::processor::treaty::DispatchError::Unsupported),
            STALE => Err(limen_server::metal::processor::treaty::DispatchError::Gone),
            STOP => Ok(()),
            _ => unreachable!(),
        }
    );
}

fn arm() {
    let clock = hpet().clock();
    let target = clock
        .sample()
        .unwrap()
        .after(Duration::from_millis(120))
        .unwrap();
    RECEPTION.owner().with_timer(|timer| {
        assert_eq!(
            timer.recheck(clock, Some(target)).unwrap(),
            ReminderProgress::Armed
        );
        assert!(timer.countdown().is_some());
    });
}

fn drain() {
    RECEPTION.owner().with_timer(|timer| {
        assert_eq!(
            timer.recheck(hpet().clock(), None).unwrap(),
            ReminderProgress::Idle
        );
    });
}

pub(super) fn check(execution: &'static Resident) {
    let mut prior = None;
    for mode in [OUTSIDE, STALE, STOP, OUTSIDE] {
        MODE.store(mode, Ordering::Relaxed);
        let unit =
            unsafe { limen_server::cross::founding::create(&execution.units, terminal_work) }
                .unwrap();
        let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
        arm();
        let before = ordinary_state();
        let leave = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        MODE.store(0, Ordering::Relaxed);
        assert_eq!(ordinary_state(), before);
        assert_eq!(leave.unit(), unit);
        assert_eq!(leave.admission(), admission);
        assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
        if let Some(previous) = prior {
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
        unsafe { (&raw mut EXPECTED).write(Some(leave)) };
        assert_eq!(
            ending::finish_end(&execution.units, &execution.room, unit),
            Err(EndingError::Busy)
        );
        assert_eq!(
            execution.units.lifecycle(unit),
            Ok(if mode == STOP {
                Lifecycle::Living
            } else {
                Lifecycle::Ending
            })
        );
        drain();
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
        prior = Some(leave);
    }
    write("PASS x86-native-stop outside=2 stale=1 cancelled=1 leaves=4\n");
    check_recovery(execution);
    MODE.store(PREEMPT, Ordering::Relaxed);
    preemption::check(
        execution,
        recovery_span(),
        (&raw const limen_test_x86_recover_enabled).addr(),
        |dispatch| {
            let previous = RECEPTION.owner().captured.load(Ordering::Acquire);
            let deadline = hpet()
                .clock()
                .sample()
                .unwrap()
                .after(Duration::from_millis(120))
                .unwrap();
            RECEPTION.owner().with_timer(|timer| {
                preemption::schedule(execution, timer, deadline);
            });
            let leave = dispatch();
            assert!(RECEPTION.owner().captured.load(Ordering::Acquire) > previous);
            drain();
            leave
        },
    );
    MODE.store(0, Ordering::Relaxed);
    write(
        "PASS x86-kernel-preemption timer=1 missed-tick-rearmed=1 fifo=1 resumed=1 cooperative-yield=1\n",
    );
}

fn wait_outside(gate: &AtomicU8) {
    unsafe {
        asm!(
            "sti",
            "2: cmp byte ptr [{gate}], 0",
            "jne 2b",
            "cli",
            gate = in(reg) gate.as_ptr(),
            options(nostack),
        )
    };
}

fn preemption_wait(gate: &AtomicU8) {
    unsafe { recoverable(gate.as_ptr()) };
}

unsafe extern "C" {
    static limen_test_x86_discard_begin: u8;
    static limen_test_x86_discard_end: u8;
    static limen_test_x86_recover_begin: u8;
    static limen_test_x86_recover_enabled: u8;
    static limen_test_x86_recover_end: u8;
}

fn discard_span() -> Range<usize> {
    (&raw const limen_test_x86_discard_begin).addr()..(&raw const limen_test_x86_discard_end).addr()
}

fn recovery_span() -> Range<usize> {
    (&raw const limen_test_x86_recover_begin).addr()..(&raw const limen_test_x86_recover_end).addr()
}

fn terminal_work(current: &mut Current) -> u64 {
    let occupancy = unsafe { current.allow_stop_in(discard_span()) }.unwrap();
    let mode = MODE.load(Ordering::Relaxed);
    if mode != STALE {
        unsafe { (&raw mut EXPECTED).write(Some(occupancy)) };
    }
    let captured = &RECEPTION.owner().captured;
    let previous = captured.load(Ordering::Acquire);
    if mode == OUTSIDE {
        unsafe {
            asm!(
                "sti",
                "2: cmp qword ptr [{captured}], {previous}",
                "jne 3f",
                "pause",
                "jmp 2b",
                "3: cli",
                captured = in(reg) captured.as_ptr(),
                previous = in(reg) previous,
                options(nostack),
            );
        }
    } else {
        unsafe { discardable(captured.as_ptr(), previous) };
        assert_ne!(mode, STOP, "discarded Unit resumed");
    }
    RETURNED
}

#[unsafe(naked)]
unsafe extern "sysv64" fn discardable(captured: *const usize, previous: usize) {
    naked_asm!(
        ".global limen_test_x86_discard_begin",
        "limen_test_x86_discard_begin:",
        "sti",
        "2: cmp qword ptr [rdi], rsi",
        "jne 3f",
        "pause",
        "jmp 2b",
        "3: cli",
        ".global limen_test_x86_discard_end",
        "limen_test_x86_discard_end:",
        "ret",
    );
}

#[inline(never)]
fn ordinary_state() -> (usize, u16, u32) {
    let stack: usize;
    let mut control = 0u16;
    let mut mxcsr = 0u32;
    let flags: usize;
    unsafe {
        asm!(
            "mov {stack}, rsp", "fnstcw word ptr [{control}]", "stmxcsr dword ptr [{mxcsr}]",
            stack = out(reg) stack,
            control = in(reg) &mut control,
            mxcsr = in(reg) &mut mxcsr,
            options(nostack, preserves_flags),
        );
        asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags));
    }
    assert_eq!(flags & (1 << 9), 0);
    (stack, control, mxcsr)
}

fn check_recovery(execution: &'static Resident) {
    let unit = unsafe { limen_server::cross::founding::create(&execution.units, recoverable_work) }
        .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    let peer =
        unsafe { limen_server::cross::founding::create(&execution.units, interloper) }.unwrap();
    let peer_admission = admission::submit(&execution.units, &execution.room, peer).unwrap();
    let mut prior = None;
    for stage in 0..3 {
        if let Some(previous) = prior {
            assert_eq!(
                occupancy_entry::enter(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal
                ),
                Err(OccupancyError::Unsupported)
            );
            assert_eq!(
                unsafe {
                    occupancy_entry::enter_recoverable(
                        &execution.units,
                        &execution.room,
                        &execution.dispatchers,
                        execution.terminal,
                        discard_span(),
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
                    previous
                ),
                Err(OccupancyError::Gone)
            );
            GATES[stage - 1].store(0, Ordering::Release);
        }
        MODE.store(if stage < 2 { STOP } else { 0 }, Ordering::Relaxed);
        arm();
        let captured = RECEPTION.owner().captured.load(Ordering::Acquire);
        let before = ordinary_state();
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
        MODE.store(0, Ordering::Relaxed);
        assert_eq!(ordinary_state(), before);
        if stage == 2 {
            receive_next(captured);
        }
        assert_eq!(leave.unit(), unit);
        assert_eq!(leave.admission(), admission);
        assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
        assert_eq!(ENTRIES.load(Ordering::Relaxed), 1);
        assert_eq!(usize::from(STAGES.load(Ordering::Relaxed)), stage);
        if let Some(previous) = prior {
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
        assert_eq!(
            execution.units.lifecycle(unit),
            Ok(if stage < 2 {
                Lifecycle::Living
            } else {
                Lifecycle::Ending
            })
        );
        assert_eq!(
            ending::finish_end(&execution.units, &execution.room, unit),
            Err(EndingError::Busy)
        );
        drain();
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
            assert_eq!(INTERLEAVED.load(Ordering::Relaxed), 1);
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
        prior = Some(leave);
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
    write("PASS x86-native-recovery stopped=2 resumed=2 leaves=3 interleaved=1 registers=1\n");
}

fn interloper(current: &mut Current) -> u64 {
    assert!(current.occupancy().is_ok());
    assert_eq!(INTERLEAVED.fetch_add(1, Ordering::Relaxed), 0);
    23
}

fn recoverable_work(current: &mut Current) -> u64 {
    assert_eq!(ENTRIES.fetch_add(1, Ordering::Relaxed), 0);
    let (stack, control, mxcsr) = ordinary_state();
    let control = control ^ (1 << 10);
    let mxcsr = mxcsr ^ (1 << 13);
    unsafe {
        asm!(
            "fldcw word ptr [{control}]",
            "ldmxcsr dword ptr [{mxcsr}]",
            control = in(reg) &control,
            mxcsr = in(reg) &mxcsr,
            options(nostack, readonly, preserves_flags),
        );
    }
    for gate in &GATES {
        let occupancy = current.occupancy().unwrap();
        unsafe { (&raw mut EXPECTED).write(Some(occupancy)) };
        unsafe { recoverable(gate.as_ptr()) };
        assert_eq!(ordinary_state(), (stack, control, mxcsr));
        assert_ne!(current.occupancy().unwrap(), occupancy);
        STAGES.fetch_add(1, Ordering::Relaxed);
    }
    RETURNED
}

/// All live values in the native span must survive each asynchronous return.
/// No flag-changing instruction is executed in the wait loop.
#[unsafe(naked)]
unsafe extern "sysv64" fn recoverable(gate: *const u8) {
    naked_asm!(
        "sub rsp, 16",
        "fld1",
        "mov r8, 0x11223344",
        "mov r11, 0x55667788",
        "movq xmm0, r8",
        "punpcklqdq xmm0, xmm0",
        "movq xmm15, r11",
        "punpcklqdq xmm15, xmm15",
        "mov r10, 1000000000",
        "xor eax, eax",
        "stc",
        ".global limen_test_x86_recover_begin",
        "limen_test_x86_recover_begin:",
        "sti",
        ".global limen_test_x86_recover_enabled",
        "limen_test_x86_recover_enabled:",
        "2: movzx ecx, byte ptr [rdi]",
        "jrcxz 3f",
        "pause",
        "lea r10, [r10 - 1]",
        "mov rcx, r10",
        "jrcxz 5f",
        "jmp 2b",
        "5: cli",
        "ud2",
        "3: cli",
        ".global limen_test_x86_recover_end",
        "limen_test_x86_recover_end:",
        "pushfq",
        "pop rax",
        "and eax, 0x45",
        "cmp eax, 0x45",
        "jne 4f",
        "cmp r8, 0x11223344",
        "jne 4f",
        "cmp r11, 0x55667788",
        "jne 4f",
        "movq rax, xmm0",
        "cmp rax, r8",
        "jne 4f",
        "pshufd xmm1, xmm0, 0x4e",
        "movq rax, xmm1",
        "cmp rax, r8",
        "jne 4f",
        "movq rax, xmm15",
        "cmp rax, r11",
        "jne 4f",
        "pshufd xmm1, xmm15, 0x4e",
        "movq rax, xmm1",
        "cmp rax, r11",
        "jne 4f",
        "fstp qword ptr [rsp]",
        "movabs rax, 0x3ff0000000000000",
        "cmp qword ptr [rsp], rax",
        "jne 4f",
        "add rsp, 16",
        "ret",
        "4: ud2",
    );
}
