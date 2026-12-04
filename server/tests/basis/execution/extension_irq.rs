//! Real timer interruption and recoverable Unit switch with live extensions.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};
use limen_server::cross::execution::{self as handoff, Current, Error};

use limen_server::{
    basis::{
        room::Occupancy,
        unit::{End, Lifecycle},
    },
    entry::boot::Boot,
    metal::{
        interrupt::treaty::{AbsoluteTimer, TimerReceipt},
        processor::treaty::extension::{Body, Component, Floating, Image, Pause, Segment, Supply},
    },
};

#[path = "../../metal/interrupt/riscv64/internal/timer/reception.rs"]
mod reception;
#[path = "riscv_timer.rs"]
mod setup;

struct Material {
    floating: [u64; 33],
    vector: [u64; 132],
    segment: MaybeUninit<Segment<'static>>,
    supply: MaybeUninit<Supply>,
}

impl Material {
    const fn new() -> Self {
        Self {
            floating: [0; 33],
            vector: [0; 132],
            segment: MaybeUninit::uninit(),
            supply: MaybeUninit::uninit(),
        }
    }

    unsafe fn prepare(
        material: *mut Self,
        boot: &Boot<'_>,
        shape: Floating,
        bytes: Option<usize>,
        seed: usize,
    ) {
        let (actual, component) = unsafe { Component::floating(boot.riscv_cpus()) }.unwrap();
        assert_eq!(actual, shape);
        let words = component.words();
        let mut floating = unsafe {
            Image::new(
                component,
                &mut (&mut *(&raw mut (*material).floating))[..words],
            )
        }
        .unwrap();
        let mut vector = bytes.map(|bytes| {
            let component = unsafe { Component::vector(boot.riscv_cpus()) }.unwrap();
            let words = component.words();
            assert_eq!(words, 4 + 4 * bytes);
            unsafe {
                Image::new(
                    component,
                    &mut (&mut *(&raw mut (*material).vector))[..words],
                )
            }
            .unwrap()
        });
        let body: Body = if seed == 3 {
            floating = unsafe {
                floating
                    .with_first_use((&raw const limen_test_first_float).addr())
                    .unwrap()
            };
            vector = vector.map(|image| unsafe {
                image
                    .with_first_use((&raw const limen_test_first_vector).addr())
                    .unwrap()
            });
            lazy
        } else if vector.is_some() {
            combined
        } else {
            single
        };
        let recovery = if seed == 3 { lazy_span() } else { span() };
        let segment = unsafe {
            Segment::new(floating, vector, body, seed)
                .unwrap()
                .with_recovery(recovery)
        }
        .unwrap();
        let stored = unsafe { (&mut *(&raw mut (*material).segment)).write(segment) };
        unsafe { (&mut *(&raw mut (*material).supply)).write(Supply::new(stored)) };
    }
}

static mut FIRST: Material = Material::new();
static mut SECOND: Material = Material::new();
static mut LAZY: Material = Material::new();
static mut DISCARD: Material = Material::new();
static mut EXPECTED: Option<Occupancy> = None;
static STOP: AtomicBool = AtomicBool::new(false);
static PREEMPT: AtomicBool = AtomicBool::new(false);
static PREEMPTED: AtomicBool = AtomicBool::new(false);
static B_RAN: AtomicBool = AtomicBool::new(false);
static A_ENTRIES: AtomicUsize = AtomicUsize::new(0);
static OBSERVED: AtomicUsize = AtomicUsize::new(0);
static VECTOR: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    static limen_test_extension_single_begin: u8;
    static limen_test_extension_single_end: u8;
    static limen_test_extension_combined_begin: u8;
    static limen_test_extension_combined_end: u8;
    static limen_test_lazy_irq_begin: u8;
    static limen_test_lazy_irq_end: u8;
    static limen_test_first_float: u8;
    static limen_test_first_vector: u8;
}

fn lazy_span() -> core::ops::Range<usize> {
    (&raw const limen_test_lazy_irq_begin).addr()..(&raw const limen_test_lazy_irq_end).addr()
}

fn span() -> core::ops::Range<usize> {
    if VECTOR.load(Ordering::Relaxed) {
        (&raw const limen_test_extension_combined_begin).addr()
            ..(&raw const limen_test_extension_combined_end).addr()
    } else {
        (&raw const limen_test_extension_single_begin).addr()
            ..(&raw const limen_test_extension_single_end).addr()
    }
}

pub fn check(boot: Boot<'_>, shape: Floating, bytes: Option<usize>, complete: fn() -> !) -> ! {
    VECTOR.store(bytes.is_some(), Ordering::Relaxed);
    unsafe { Material::prepare(&raw mut FIRST, &boot, shape, bytes, 1) };
    unsafe { Material::prepare(&raw mut SECOND, &boot, shape, bytes, 2) };
    unsafe { Material::prepare(&raw mut LAZY, &boot, shape, bytes, 3) };
    unsafe { Material::prepare(&raw mut DISCARD, &boot, shape, bytes, 4) };
    setup::run(boot, None, schedule, complete)
}

fn extensions_off() {
    let status: usize;
    unsafe { asm!("csrr {}, sstatus", out(reg) status, options(nostack, nomem)) };
    assert_eq!(status & ((3 << 13) | (3 << 9) | (3 << 15) | 2), 0);
}

fn after(receipt: TimerReceipt<'_>) {
    // The actual entry must have preserved and closed both groups before
    // executing any ordinary Rust Handler, even when no stop is requested.
    extensions_off();
    if PREEMPT.load(Ordering::Relaxed) {
        assert_eq!(
            setup::execution().dispatchers.request_preempt(receipt),
            Ok(true)
        );
        PREEMPTED.store(true, Ordering::Release);
    } else if STOP.load(Ordering::Relaxed) {
        let occupancy = unsafe { (&raw const EXPECTED).read() }.unwrap();
        setup::execution()
            .dispatchers
            .request_stop(receipt, occupancy)
            .unwrap();
    }
    OBSERVED.fetch_add(1, Ordering::Release);
}

fn work(current: &mut Current) -> u64 {
    let occupancy = current.occupancy().unwrap();
    unsafe { (&raw mut EXPECTED).write(Some(occupancy)) };
    let result = unsafe { current.run_segment() }.unwrap();
    extensions_off();
    result as u64
}

fn schedule(
    setup::Prepared {
        mut timer,
        direct,
        complete,
    }: setup::Prepared,
) -> ! {
    assert!(direct);
    reception::install();
    let execution = setup::execution();
    handoff::attach(&execution.room, &execution.dispatchers).unwrap();
    let first = unsafe {
        handoff::create_segment(
            &execution.units,
            work,
            (&*(&raw const FIRST.supply)).assume_init_ref(),
            None,
        )
    }
    .unwrap();
    let second = unsafe {
        handoff::create_segment(
            &execution.units,
            work,
            (&*(&raw const SECOND.supply)).assume_init_ref(),
            None,
        )
    }
    .unwrap();
    let admission = handoff::submit(&execution.units, &execution.room, first).unwrap();
    handoff::submit(&execution.units, &execution.room, second).unwrap();
    let span = span();

    // The segment may only enter with its original trusted recovery span.
    assert_eq!(
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(Error::Unsupported)
    );
    assert_eq!(
        unsafe {
            handoff::enter_recoverable(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
                span.start..span.end - 1,
            )
        },
        Err(Error::Unsupported)
    );

    STOP.store(true, Ordering::Relaxed);
    let target = setup::counter()
        .clock()
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let stopped = reception::capture(&mut timer, Some(after), |_| unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            span.clone(),
        )
        .unwrap()
        .unwrap()
    });
    assert_eq!(stopped.unit(), first);
    assert_eq!(stopped.admission(), admission);
    assert_eq!(execution.units.lifecycle(first), Ok(Lifecycle::Live));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(stopped)));
    assert_eq!(
        handoff::finish_end(&execution.units, &execution.room, first),
        Err(Error::Busy)
    );
    assert_eq!(OBSERVED.load(Ordering::Acquire), 1);
    extensions_off();
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        stopped,
    )
    .unwrap();
    setup::clear_inherited(setup::counter(), &mut timer);
    setup::check_comparison(&timer, None, true);

    // Another Unit overwrites the real registers. Its IRQ takes the same
    // capture path but returns directly to that Unit, without a stop.
    STOP.store(false, Ordering::Relaxed);
    let target = setup::counter()
        .clock()
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let returned = reception::capture(&mut timer, Some(after), |_| unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            span.clone(),
        )
        .unwrap()
        .unwrap()
    });
    assert_eq!(returned.unit(), second);
    assert_eq!(execution.units.lifecycle(second), Ok(Lifecycle::Ending));
    assert_eq!(OBSERVED.load(Ordering::Acquire), 2);
    extensions_off();
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        returned,
    )
    .unwrap();
    handoff::finish_end(&execution.units, &execution.room, second).unwrap();
    assert_eq!(execution.units.reap(second), Ok(End::Returned { value: 2 }));
    setup::clear_inherited(setup::counter(), &mut timer);
    setup::check_comparison(&timer, None, true);

    // Resume the original interrupted PC, stack and extension snapshot,
    // not a new invocation of the native body or the other Unit's image.
    assert_eq!(
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Err(Error::Unsupported)
    );
    assert_eq!(
        unsafe {
            handoff::enter_discardable_segment(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
                span.clone(),
            )
        },
        Err(Error::Unsupported)
    );
    let resumed = unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            span.clone(),
        )
    }
    .unwrap()
    .unwrap();
    assert_eq!(resumed.unit(), first);
    assert_eq!(resumed.admission(), admission);
    assert_ne!(resumed, stopped);
    assert_eq!(resumed.processor(), stopped.processor());
    assert_eq!(execution.units.lifecycle(first), Ok(Lifecycle::Ending));
    extensions_off();
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        resumed,
    )
    .unwrap();
    handoff::finish_end(&execution.units, &execution.room, first).unwrap();
    assert_eq!(execution.units.reap(first), Ok(End::Returned { value: 1 }));
    assert_eq!(
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );

    let lazy = unsafe {
        handoff::create_segment(
            &execution.units,
            work,
            (&*(&raw const LAZY.supply)).assume_init_ref(),
            None,
        )
    }
    .unwrap();
    handoff::submit(&execution.units, &execution.room, lazy).unwrap();
    STOP.store(true, Ordering::Relaxed);
    let range = lazy_span();
    let target = setup::counter()
        .clock()
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    // The physical IRQ preserves a resident Window with every group Off.
    // Then the Unit cooperatively checks Absent, Initial and restoration.
    let stopped_lazy = reception::capture(&mut timer, Some(after), |_| unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            range.clone(),
        )
        .unwrap()
        .unwrap()
    });
    assert_eq!(stopped_lazy.unit(), lazy);
    assert_eq!(OBSERVED.load(Ordering::Acquire), 3);
    assert_eq!(execution.units.lifecycle(lazy), Ok(Lifecycle::Live));
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        stopped_lazy,
    )
    .unwrap();
    setup::clear_inherited(setup::counter(), &mut timer);

    let paused = unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            range.clone(),
        )
        .unwrap()
        .unwrap()
    };
    assert_eq!(paused.unit(), lazy);
    assert_ne!(paused, stopped_lazy);
    assert_eq!(execution.units.lifecycle(lazy), Ok(Lifecycle::Live));
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        paused,
    )
    .unwrap();

    let initialized = unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            range.clone(),
        )
        .unwrap()
        .unwrap()
    };
    assert_eq!(initialized.unit(), lazy);
    assert_ne!(paused, initialized);
    assert_eq!(execution.units.lifecycle(lazy), Ok(Lifecycle::Live));
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        initialized,
    )
    .unwrap();

    let ended = unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            range,
        )
        .unwrap()
        .unwrap()
    };
    assert_eq!(ended.unit(), lazy);
    assert_eq!(execution.units.lifecycle(lazy), Ok(Lifecycle::Ending));
    extensions_off();
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        ended,
    )
    .unwrap();
    handoff::finish_end(&execution.units, &execution.room, lazy).unwrap();
    assert_eq!(execution.units.reap(lazy), Ok(End::Returned { value: 3 }));

    let supply = unsafe { (&*(&raw const DISCARD.supply)).assume_init_ref() };
    let discard = unsafe { handoff::create_segment(&execution.units, work, supply, None) }.unwrap();
    handoff::submit(&execution.units, &execution.room, discard).unwrap();
    STOP.store(true, Ordering::Relaxed);
    let clock = setup::counter().clock();
    let target = clock
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let discarded = reception::capture(&mut timer, Some(after), |_| unsafe {
        handoff::enter_discardable_segment(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            span.clone(),
        )
        .unwrap()
        .unwrap()
    });
    assert_eq!(discarded.unit(), discard);
    assert_eq!(OBSERVED.load(Ordering::Acquire), 4);
    assert_eq!(
        handoff::finish_end(&execution.units, &execution.room, discard),
        Err(Error::Busy)
    );
    extensions_off();
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        discarded,
    )
    .unwrap();
    assert_eq!(execution.units.lifecycle(discard), Ok(Lifecycle::Ending));
    assert_eq!(
        unsafe { handoff::create_segment(&execution.units, work, supply, None) },
        Err(Error::Busy)
    );
    handoff::finish_end(&execution.units, &execution.room, discard).unwrap();
    assert_eq!(execution.units.reap(discard), Ok(End::Cancelled));
    setup::clear_inherited(setup::counter(), &mut timer);

    // The new Unit inherits neither the old suspended stack nor dirty data.
    STOP.store(false, Ordering::Relaxed);
    let fresh = unsafe { handoff::create_segment(&execution.units, work, supply, None) }.unwrap();
    handoff::submit(&execution.units, &execution.room, fresh).unwrap();
    let returned = unsafe {
        handoff::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            span,
        )
        .unwrap()
        .unwrap()
    };
    assert_eq!(returned.unit(), fresh);
    assert_eq!(execution.units.lifecycle(fresh), Ok(Lifecycle::Ending));
    handoff::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        returned,
    )
    .unwrap();
    handoff::finish_end(&execution.units, &execution.room, fresh).unwrap();
    assert_eq!(execution.units.reap(fresh), Ok(End::Returned { value: 4 }));
    extensions_off();

    // A subsequent integer-only IRQ must not recover either retired
    // segment's Window. The ordinary receiver still works on the dispatcher.
    let clock = setup::counter().clock();
    let target = clock
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    reception::receive(
        &mut timer,
        clock.sample().unwrap().count() + clock.frequency().get(),
    );
    extensions_off();
    setup::clear_inherited(setup::counter(), &mut timer);
    check_plain_preemption(execution, &mut timer);
    complete()
}

fn check_plain_preemption(
    execution: &'static guest::execution::Resident,
    timer: &mut limen_server::metal::interrupt::riscv64::internal::timer::Timer<'static>,
) {
    PREEMPTED.store(false, Ordering::Relaxed);
    B_RAN.store(false, Ordering::Relaxed);
    A_ENTRIES.store(0, Ordering::Relaxed);
    PREEMPT.store(true, Ordering::Relaxed);

    let a = unsafe { handoff::create(&execution.units, preempted_a) }.unwrap();
    let b = unsafe { handoff::create(&execution.units, preempted_b) }.unwrap();
    handoff::submit(&execution.units, &execution.room, a).unwrap();
    handoff::submit(&execution.units, &execution.room, b).unwrap();

    let previous = OBSERVED.load(Ordering::Acquire);
    let target = setup::counter()
        .clock()
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let interrupted = reception::capture(timer, Some(after), |_| {
        handoff::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .expect("timer preempted the first Unit")
    });
    PREEMPT.store(false, Ordering::Relaxed);
    assert_eq!(interrupted.unit(), a);
    assert_eq!(OBSERVED.load(Ordering::Acquire), previous + 1);
    assert!(PREEMPTED.load(Ordering::Acquire));
    setup::clear_inherited(setup::counter(), timer);
    setup::check_comparison(timer, None, true);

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
    write("PASS riscv64-kernel-preemption timer=1 fifo=1 resumed=1 cooperative-api=retained\n");
}

fn preempted_a(_: &mut Current) -> u64 {
    assert_eq!(A_ENTRIES.fetch_add(1, Ordering::Relaxed), 0);
    unsafe { asm!("csrsi sstatus, 2", options(nostack)) };
    while !PREEMPTED.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    unsafe { asm!("csrci sstatus, 2", options(nostack)) };
    assert!(B_RAN.load(Ordering::Acquire));
    0xa
}

fn preempted_b(_: &mut Current) -> u64 {
    assert!(!B_RAN.swap(true, Ordering::AcqRel));
    0xb
}

#[unsafe(naked)]
unsafe extern "C" fn lazy(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        ".option push",
        ".option arch, +v",
        "addi sp, sp, -32",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "mv s0, a0",
        "mv s1, a1",
        "la t0, {vector}",
        "lbu s2, 0(t0)",
        ".global limen_test_lazy_irq_begin",
        "limen_test_lazy_irq_begin:",
        "csrsi sstatus, 2",
        "2: la t0, {observed}",
        "ld t1, 0(t0)",
        "li t2, 3",
        "bltu t1, t2, 2b",
        "csrci sstatus, 2",
        ".global limen_test_lazy_irq_end",
        "limen_test_lazy_irq_end:",
        "mv a0, s0",
        "jalr s1",
        "li t0, 1",
        "beqz s2, 3f",
        "li t0, 0x11",
        "3: bne a0, t0, 7f",
        "csrr t0, sstatus",
        "li t1, 0x6600",
        "and t0, t0, t1",
        "bnez t0, 7f",
        ".global limen_test_first_float",
        "limen_test_first_float:",
        "csrr t0, fcsr",
        "bnez t0, 7f",
        "beqz s2, 4f",
        ".global limen_test_first_vector",
        "limen_test_first_vector:",
        "csrr t0, vcsr",
        "bnez t0, 7f",
        "csrr t0, vl",
        "bnez t0, 7f",
        "csrr t0, vtype",
        "bnez t0, 7f",
        "csrr t0, vstart",
        "bnez t0, 7f",
        "4: mv a0, s0",
        "jalr s1",
        "li t0, 2",
        "beqz s2, 5f",
        "li t0, 0x22",
        "5: bne a0, t0, 7f",
        "csrr t0, fcsr",
        "bnez t0, 7f",
        "bnez s2, 6f",
        "fmv.x.w t0, f8",
        "j 8f",
        "6: fmv.x.d t0, f8",
        "bnez t0, 7f",
        "vsetvli t0, zero, e8, m1, ta, ma",
        "vmv.x.s t0, v0",
        "bnez t0, 7f",
        "vmv.x.s t0, v8",
        "bnez t0, 7f",
        "vmv.x.s t0, v31",
        "8: bnez t0, 7f",
        "li a0, 3",
        "j 9f",
        "7: li a0, 0",
        "9: ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        ".option pop",
        vector = sym VECTOR,
        observed = sym OBSERVED,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn single(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        "fmv.x.w t0, f8",
        "bnez t0, 3f",
        "fmv.w.x f0, a2",
        "addi t0, a2, 8",
        "fmv.w.x f8, t0",
        "addi t0, a2, 31",
        "fmv.w.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        ".global limen_test_extension_single_begin",
        "limen_test_extension_single_begin:",
        "csrsi sstatus, 2",
        "2: la t0, {observed}",
        "ld t1, 0(t0)",
        "bltu t1, a2, 2b",
        "csrci sstatus, 2",
        ".global limen_test_extension_single_end",
        "limen_test_extension_single_end:",
        "fmv.x.w t0, f0",
        "bne t0, a2, 3f",
        "fmv.x.w t0, f8",
        "addi t1, a2, 8",
        "bne t0, t1, 3f",
        "fmv.x.w t0, f31",
        "addi t1, a2, 31",
        "bne t0, t1, 3f",
        "csrr t0, fcsr",
        "li t1, 0x21",
        "bne t0, t1, 3f",
        "mv a0, a2",
        "ret",
        "3: li a0, 0",
        "ret",
        observed = sym OBSERVED,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn combined(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        ".option push",
        ".option arch, +v",
        "fmv.x.d t0, f8",
        "bnez t0, 3f",
        "vsetvli t0, zero, e8, m1, ta, ma",
        "vmv.x.s t0, v8",
        "bnez t0, 3f",
        "fmv.d.x f0, a2",
        "addi t0, a2, 8",
        "fmv.d.x f8, t0",
        "addi t0, a2, 31",
        "fmv.d.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        "vsetvli t0, zero, e8, m1, ta, ma",
        "vmv.v.x v0, a2",
        "addi t0, a2, 8",
        "vmv.v.x v8, t0",
        "addi t0, a2, 31",
        "vmv.v.x v31, t0",
        "li t0, 5",
        "csrw vcsr, t0",
        "li t0, 1",
        "csrw vstart, t0",
        ".global limen_test_extension_combined_begin",
        "limen_test_extension_combined_begin:",
        "csrsi sstatus, 2",
        "2: la t0, {observed}",
        "ld t1, 0(t0)",
        "bltu t1, a2, 2b",
        "csrci sstatus, 2",
        ".global limen_test_extension_combined_end",
        "limen_test_extension_combined_end:",
        "fmv.x.d t0, f0",
        "bne t0, a2, 3f",
        "fmv.x.d t0, f8",
        "addi t1, a2, 8",
        "bne t0, t1, 3f",
        "fmv.x.d t0, f31",
        "addi t1, a2, 31",
        "bne t0, t1, 3f",
        "csrr t0, fcsr",
        "li t1, 0x21",
        "bne t0, t1, 3f",
        "csrr t0, vstart",
        "li t1, 1",
        "bne t0, t1, 3f",
        "csrr t0, vcsr",
        "li t1, 5",
        "bne t0, t1, 3f",
        "csrr t0, vl",
        "csrr t1, vlenb",
        "bne t0, t1, 3f",
        "csrr t0, vtype",
        "li t1, 0xc0",
        "bne t0, t1, 3f",
        "csrw vstart, zero",
        "vmv.x.s t0, v0",
        "bne t0, a2, 3f",
        "vmv.x.s t0, v8",
        "addi t1, a2, 8",
        "bne t0, t1, 3f",
        "vmv.x.s t0, v31",
        "addi t1, a2, 31",
        "bne t0, t1, 3f",
        "mv a0, a2",
        "ret",
        "3: li a0, 0",
        "ret",
        ".option pop",
        observed = sym OBSERVED,
    );
}
