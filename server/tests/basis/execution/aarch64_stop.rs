//! Exercise terminal native return through the actual virtual timer and GIC.

use core::{
    arch::{asm, naked_asm},
    ptr,
    sync::atomic::{AtomicPtr, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed},
    time::Duration,
};

use kernel::{
    basis::{
        execution::{Current, Error, Execution},
        room::Occupancy,
        unit::{End, Lifecycle},
    },
    metal::{
        chrono::aarch64::counter::VirtualCounter,
        interrupt::{
            aarch64::{
                gic::{
                    cpu_interface::CpuInterface, reception::State as Reception,
                    redistributor::input::Ppi,
                },
                timer::{GenericTimer, State, VirtualTimer},
            },
            treaty::{AbsoluteTimer, TimerReceipt},
        },
        platform::boot::treaty::write,
    },
};

use super::reception;

const OUTSIDE: u8 = 1;
const STALE: u8 = 2;
const STOP: u8 = 3;
const RETURNED: u64 = 11;

static MODE: AtomicU8 = AtomicU8::new(0);
static STACK: AtomicUsize = AtomicUsize::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(0);
static CAPTURED: AtomicPtr<bool> = AtomicPtr::new(ptr::null_mut());
static mut EXPECTED: Option<Occupancy> = None;
static mut EXECUTION: Option<&'static Execution> = None;

pub(super) fn check(
    execution: &'static Execution,
    counter: &VirtualCounter<'static>,
    description: GenericTimer<'static>,
    receiver: &mut CpuInterface<'static>,
    ppi: &mut Ppi<'static, 'static>,
) {
    unsafe { (&raw mut EXECUTION).write(Some(execution)) };
    let clock = counter.clock();
    let mut previous = None;
    for mode in [OUTSIDE, STALE, STOP, OUTSIDE] {
        MODE.store(mode, Relaxed);
        let unit = unsafe { execution.create(work) }.unwrap();
        let admission = execution.submit(unit).unwrap();
        receiver.prepare_ppi(ppi).unwrap();
        let mut timer = unsafe { VirtualTimer::admit(description, counter, ppi) }.unwrap();
        let start = clock.sample().unwrap();
        LIMIT.store(start.count() + clock.frequency().get(), Relaxed);
        timer
            .arm_at(start.after(Duration::from_millis(20)).unwrap())
            .unwrap();
        let before = ordinary_state();
        let leave = reception::capture(receiver, &mut timer, Some(after_receipt), |captured| {
            CAPTURED.store(captured.as_ptr(), Relaxed);
            execution.enter().unwrap().unwrap()
        });
        CAPTURED.store(ptr::null_mut(), Relaxed);
        assert_eq!(ordinary_state(), before);
        assert_eq!(before.1 & 0x3c0, 0x3c0);
        assert_eq!(leave.unit(), unit);
        assert_eq!(leave.admission(), admission);
        assert_eq!(execution.pending_leave(), Ok(Some(leave)));
        assert_eq!(execution.enter(), Err(Error::Busy));
        assert_eq!(timer.state(), State::Idle);
        assert!(timer.stopped_ppi().is_none());
        assert_eq!(receiver.state(), Reception::Empty);
        if let Some(previous) = previous {
            assert_ne!(leave, previous);
            assert_eq!(execution.vacate(previous), Err(Error::Gone));
        }
        previous = Some(leave);
        unsafe { (&raw mut EXPECTED).write(Some(leave)) };
        assert_eq!(
            execution.lifecycle(unit),
            Ok(if mode == STOP {
                Lifecycle::Live
            } else {
                Lifecycle::Ending
            })
        );
        assert_eq!(execution.finish_end(unit), Err(Error::Busy));
        execution.vacate(leave).unwrap();
        execution.finish_end(unit).unwrap();
        assert_eq!(
            execution.reap(unit),
            Ok(if mode == STOP {
                End::Cancelled
            } else {
                End::Returned { value: RETURNED }
            })
        );
        assert_eq!(execution.pending_leave(), Ok(None));
        assert_eq!(execution.vacate(leave), Err(Error::Gone));
    }
    assert_eq!(execution.enter(), Ok(None));
    write("PASS arm-native-stop outside=2 stale=1 cancelled=1 vacate=4 reused=1\n");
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
    let occupancy = unsafe { (&raw const EXPECTED).read() }.unwrap();
    assert_eq!(
        execution.request_stop(receipt, occupancy),
        match MODE.load(Relaxed) {
            OUTSIDE => Err(Error::Unsupported),
            STALE => Err(Error::Gone),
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
