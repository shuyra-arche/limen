//! Real timer interruption and recoverable Unit switch with live extensions.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

use limen_server::{
    basis::{
        execution::{Current, Error},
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
        let floating = unsafe {
            Image::new(
                component,
                &mut (&mut *(&raw mut (*material).floating))[..words],
            )
        }
        .unwrap();
        let vector = bytes.map(|bytes| {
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
        let body: Body = if vector.is_some() { combined } else { single };
        let segment = unsafe {
            Segment::new(floating, vector, body, seed)
                .unwrap()
                .with_recovery(span())
        }
        .unwrap();
        let stored = unsafe { (&mut *(&raw mut (*material).segment)).write(segment) };
        unsafe { (&mut *(&raw mut (*material).supply)).write(Supply::new(stored)) };
    }
}

static mut FIRST: Material = Material::new();
static mut SECOND: Material = Material::new();
static mut EXPECTED: Option<Occupancy> = None;
static STOP: AtomicBool = AtomicBool::new(false);
static OBSERVED: AtomicUsize = AtomicUsize::new(0);
static VECTOR: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    static limen_test_extension_single_begin: u8;
    static limen_test_extension_single_end: u8;
    static limen_test_extension_combined_begin: u8;
    static limen_test_extension_combined_end: u8;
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
    if STOP.load(Ordering::Relaxed) {
        let occupancy = unsafe { (&raw const EXPECTED).read() }.unwrap();
        setup::execution().request_stop(receipt, occupancy).unwrap();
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
    execution.attach().unwrap();
    let first =
        unsafe { execution.create_segment(work, (&*(&raw const FIRST.supply)).assume_init_ref()) }
            .unwrap();
    let second =
        unsafe { execution.create_segment(work, (&*(&raw const SECOND.supply)).assume_init_ref()) }
            .unwrap();
    let admission = execution.submit(first).unwrap();
    execution.submit(second).unwrap();
    let span = span();

    // The segment may only enter with its original trusted recovery span.
    assert_eq!(execution.enter(), Err(Error::Unsupported));
    assert_eq!(
        unsafe { execution.enter_recoverable(span.start..span.end - 1) },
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
        execution.enter_recoverable(span.clone()).unwrap().unwrap()
    });
    assert_eq!(stopped.unit(), first);
    assert_eq!(stopped.admission(), admission);
    assert_eq!(execution.lifecycle(first), Ok(Lifecycle::Live));
    assert_eq!(execution.pending_leave(), Ok(Some(stopped)));
    assert_eq!(execution.finish_end(first), Err(Error::Busy));
    assert_eq!(OBSERVED.load(Ordering::Acquire), 1);
    extensions_off();
    execution.vacate(stopped).unwrap();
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
        execution.enter_recoverable(span.clone()).unwrap().unwrap()
    });
    assert_eq!(returned.unit(), second);
    assert_eq!(execution.lifecycle(second), Ok(Lifecycle::Ending));
    assert_eq!(OBSERVED.load(Ordering::Acquire), 2);
    extensions_off();
    execution.vacate(returned).unwrap();
    execution.finish_end(second).unwrap();
    assert_eq!(execution.reap(second), Ok(End::Returned { value: 2 }));
    setup::clear_inherited(setup::counter(), &mut timer);
    setup::check_comparison(&timer, None, true);

    // Resume the original interrupted PC, stack and extension snapshot,
    // not a new invocation of the native body or the other Unit's image.
    assert_eq!(execution.enter(), Err(Error::Unsupported));
    let resumed = unsafe { execution.enter_recoverable(span) }
        .unwrap()
        .unwrap();
    assert_eq!(resumed.unit(), first);
    assert_eq!(resumed.admission(), admission);
    assert_ne!(resumed, stopped);
    assert_eq!(resumed.processor(), stopped.processor());
    assert_eq!(execution.lifecycle(first), Ok(Lifecycle::Ending));
    extensions_off();
    execution.vacate(resumed).unwrap();
    execution.finish_end(first).unwrap();
    assert_eq!(execution.reap(first), Ok(End::Returned { value: 1 }));
    assert_eq!(execution.enter(), Ok(None));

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
    complete()
}

#[unsafe(naked)]
unsafe extern "C" fn single(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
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
