//! Real timer interruption and recoverable Unit switch with live extensions.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::Error as OccupancyError;
use metal_riscv64::processor::execution::component::{
    Body, Component, Floating, Image, Pause, Segment,
};

use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;

use {
    limen_server::{
        basis::{
            room::Occupancy,
            unit::{End, Lifecycle},
        },
        entry::boot::Boot,
    },
    metal::{
        interrupt::treaty::{AbsoluteTimer, TimerReceipt},
        processor::treaty::extension::Supply,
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
        unsafe { (&mut *(&raw mut (*material).supply)).write(stored.supply()) };
    }
}

static mut FIRST: Material = Material::new();
static mut SECOND: Material = Material::new();
static mut LAZY: Material = Material::new();
static mut DISCARD: Material = Material::new();
static mut EXPECTED: Option<Occupancy> = None;
static STOP: AtomicBool = AtomicBool::new(false);
static OBSERVED: AtomicUsize = AtomicUsize::new(0);
static REUSE: AtomicBool = AtomicBool::new(false);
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
    setup::run(boot, None, None, schedule, complete)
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
    // Decode the native checks only after both groups have closed.
    match result & 0xff {
        8 => panic!("lazy groups not Off before first use"),
        9 => panic!("floating first use exposed old state"),
        10 => panic!("IRQ did not retain floating with vector still absent"),
        11 => panic!("vector first use exposed old controls"),
        12 => panic!("wrong group state after cooperative restore"),
        32..=63 => panic!("IRQ changed f{}", result - 32),
        64..=95 => panic!("IRQ changed v{} byte {}", (result & 0xff) - 64, result >> 8),
        _ => result as u64,
    }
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
    participation::attach(&execution.room, &execution.dispatchers).unwrap();
    let first = unsafe {
        limen_server::cross::founding::create_segment(
            &execution.units,
            work,
            (&*(&raw const FIRST.supply)).assume_init_ref(),
            None,
        )
    }
    .unwrap();
    let second = unsafe {
        limen_server::cross::founding::create_segment(
            &execution.units,
            work,
            (&*(&raw const SECOND.supply)).assume_init_ref(),
            None,
        )
    }
    .unwrap();
    let admission = admission::submit(&execution.units, &execution.room, first).unwrap();
    admission::submit(&execution.units, &execution.room, second).unwrap();
    let span = span();

    // The segment may only enter with its original trusted recovery span.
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
                span.start..span.end - 1,
            )
        },
        Err(OccupancyError::Unsupported)
    );

    STOP.store(true, Ordering::Relaxed);
    let target = setup::counter()
        .clock()
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let stopped = reception::capture(&mut timer, Some(|_, receipt| after(receipt)), |_| unsafe {
        occupancy_entry::enter_recoverable(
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
    assert_eq!(execution.units.lifecycle(first), Ok(Lifecycle::Living));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(stopped)));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, first),
        Err(EndingError::Busy)
    );
    assert_eq!(OBSERVED.load(Ordering::Acquire), 1);
    extensions_off();
    occupancy_leave::vacate(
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
    let returned = reception::capture(&mut timer, Some(|_, receipt| after(receipt)), |_| unsafe {
        occupancy_entry::enter_recoverable(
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
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        returned,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, second).unwrap();
    assert_eq!(execution.units.reap(second), Ok(End::Returned { value: 2 }));
    setup::clear_inherited(setup::counter(), &mut timer);
    setup::check_comparison(&timer, None, true);

    // Resume the original interrupted PC, stack and extension snapshot,
    // not a new invocation of the native body or the other Unit's image.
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
            occupancy_entry::enter_discardable_segment(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
                span.clone(),
            )
        },
        Err(OccupancyError::Unsupported)
    );
    let resumed = unsafe {
        occupancy_entry::enter_recoverable(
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
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        resumed,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, first).unwrap();
    assert_eq!(execution.units.reap(first), Ok(End::Returned { value: 1 }));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );

    check_lazy(&mut timer, false);

    let supply = unsafe { (&*(&raw const DISCARD.supply)).assume_init_ref() };
    let discard = unsafe {
        limen_server::cross::founding::create_segment(&execution.units, work, supply, None)
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, discard).unwrap();
    STOP.store(true, Ordering::Relaxed);
    let clock = setup::counter().clock();
    let target = clock
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let discarded = reception::capture(&mut timer, Some(|_, receipt| after(receipt)), |_| unsafe {
        occupancy_entry::enter_discardable_segment(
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
        ending::finish_end(&execution.units, &execution.room, discard),
        Err(EndingError::Busy)
    );
    extensions_off();
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        discarded,
    )
    .unwrap();
    assert_eq!(execution.units.lifecycle(discard), Ok(Lifecycle::Ending));
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_segment(&execution.units, work, supply, None)
        },
        Err(FoundingError::Busy)
    );
    ending::finish_end(&execution.units, &execution.room, discard).unwrap();
    assert_eq!(execution.units.reap(discard), Ok(End::Cancelled));
    setup::clear_inherited(setup::counter(), &mut timer);

    // The new Unit inherits neither the old suspended stack nor dirty data.
    STOP.store(false, Ordering::Relaxed);
    let fresh = unsafe {
        limen_server::cross::founding::create_segment(&execution.units, work, supply, None)
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, fresh).unwrap();
    let returned = unsafe {
        occupancy_entry::enter_recoverable(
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
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        returned,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, fresh).unwrap();
    assert_eq!(execution.units.reap(fresh), Ok(End::Returned { value: 4 }));
    extensions_off();

    // Reclaim the same lazy material after a different Unit used the hardware.
    check_lazy(&mut timer, true);
    STOP.store(false, Ordering::Relaxed);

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

fn check_lazy(timer: &mut metal_riscv64::interrupt::timer::Timer<'_>, reuse: bool) {
    let execution = setup::execution();
    let supply = unsafe { (&*(&raw const LAZY.supply)).assume_init_ref() };
    let unit = unsafe {
        limen_server::cross::founding::create_segment(&execution.units, work, supply, None)
    }
    .unwrap();
    let admitted = admission::submit(&execution.units, &execution.room, unit).unwrap();
    STOP.store(true, Ordering::Relaxed);
    REUSE.store(reuse, Ordering::Relaxed);
    let ticks = OBSERVED.load(Ordering::Acquire);
    let enter = || unsafe {
        occupancy_entry::enter_recoverable(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
            lazy_span(),
        )
        .unwrap()
        .unwrap()
    };
    let target = setup::counter()
        .clock()
        .sample()
        .unwrap()
        .after(Duration::from_millis(20))
        .unwrap();
    timer.arm_at(target).unwrap();
    let stopped = reception::capture(timer, Some(|_, receipt| after(receipt)), |_| enter());
    assert_eq!(OBSERVED.load(Ordering::Acquire), ticks + 1);
    let (_, local) = execution.dispatchers.resident_dispatcher().unwrap();
    assert!(local.stopped().unwrap().suspended());

    // The actual timer departure and both cooperative pauses keep the same
    // claim. A competing founder must not reset either group's snapshot.
    let mut previous = None;
    for step in 0..4 {
        let leave = if step == 0 { stopped } else { enter() };
        assert_eq!((leave.unit(), leave.admission()), (unit, admitted));
        assert_eq!(leave.processor(), stopped.processor());
        assert_ne!(Some(leave), previous);
        previous = Some(leave);
        if step != 0 {
            assert!(local.stopped().unwrap().cooperative());
        }
        let expected = if step == 3 {
            Lifecycle::Ending
        } else {
            Lifecycle::Living
        };
        assert_eq!(execution.units.lifecycle(unit), Ok(expected));
        extensions_off();
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
        if step == 0 {
            setup::clear_inherited(setup::counter(), timer);
        }
        assert_eq!(
            unsafe {
                limen_server::cross::founding::create_segment(&execution.units, work, supply, None)
            },
            Err(FoundingError::Busy)
        );
    }
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(execution.units.reap(unit), Ok(End::Returned { value: 3 }));
}

#[unsafe(naked)]
unsafe extern "C" fn lazy(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        ".option push",
        ".option arch, +v",
        "addi sp, sp, -48",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "sd s3, 32(sp)",
        "sd s4, 40(sp)",
        // Preserve the failing stage through pauses and native returns.
        "li s4, 8",
        "mv s0, a0",
        "mv s1, a1",
        "la t0, {vector}",
        "lbu s2, 0(t0)",
        "la t0, {reuse}",
        "lbu s3, 0(t0)",
        // The first owner takes its IRQ and first pause with both groups Off.
        "bnez s3, 10f",
        "jal t3, 20f",
        "mv a0, s0",
        "jalr s1",
        "li t0, 1",
        "beqz s2, 3f",
        "li t0, 0x11",
        "3: bne a0, t0, 7f",
        // Reuse must start Off even though the last owner finished Dirty.
        "10: csrr t0, sstatus",
        "li t1, 0x6600",
        "and t0, t0, t1",
        "bnez t0, 7f",
        "li s4, 9",
        ".global limen_test_first_float",
        "limen_test_first_float:",
        "csrr t0, fcsr",
        "bnez t0, 7f",
        "fmv.x.w t0, f17",
        "bnez t0, 7f",
        "beqz s3, 11f",
        // The second owner takes the same IRQ with Dirty floating state
        // and a still unopened vector group. Only floating may be restored.
        "li s4, 10",
        "li t0, 0x35",
        "fmv.w.x f17, t0",
        "li t0, 0x41",
        "csrw fcsr, t0",
        "jal t3, 20f",
        "csrr t0, sstatus",
        "andi t0, t0, 0x600",
        "bnez t0, 7f",
        "mv a0, s0",
        "jalr s1",
        "li t0, 3",
        "beqz s2, 12f",
        "li t0, 0x13",
        "12: bne a0, t0, 7f",
        "11: beqz s2, 4f",
        "li s4, 11",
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
        "4: li s4, 12",
        "mv a0, s0",
        "jalr s1",
        // Initial floating on first use, Retained after the second IRQ.
        // If present, vector is independently Initial in both cases.
        "addi t0, s3, 2",
        "beqz s2, 5f",
        "ori t0, t0, 0x20",
        "5: bne a0, t0, 7f",
        "csrr t0, fcsr",
        "li t1, 0x41",
        "mul t1, t1, s3",
        "bne t0, t1, 7f",
        "fmv.x.w t0, f17",
        "li t1, 0x35",
        "mul t1, t1, s3",
        "bne t0, t1, 7f",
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
        "vmv.v.i v8, 7",
        "csrwi vcsr, 5",
        // Leave nonzero material for the next lease's first-use checks.
        "8: bnez t0, 7f",
        "li t0, 0x67",
        "fmv.w.x f17, t0",
        "li t0, 0x23",
        "csrw fcsr, t0",
        "li a0, 3",
        "j 9f",
        "7: mv a0, s4",
        "9: ld s4, 40(sp)",
        "ld s3, 32(sp)",
        "ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 48",
        "ret",
        // Both owners use the same narrow interruptible interval.
        "20: la t0, {observed}",
        "ld t2, 0(t0)",
        ".global limen_test_lazy_irq_begin",
        "limen_test_lazy_irq_begin:",
        "csrsi sstatus, 2",
        "2: ld t1, 0(t0)",
        "beq t1, t2, 2b",
        "csrci sstatus, 2",
        ".global limen_test_lazy_irq_end",
        "limen_test_lazy_irq_end:",
        "jr t3",
        ".option pop",
        vector = sym VECTOR,
        reuse = sym REUSE,
        observed = sym OBSERVED,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn single(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        "fmv.x.w t0, f8",
        "bnez t0, 3f",
        // Vary each 16-bit part with both the Unit and the register number.
        r#"
        li t3, 0x00050007
        slli t2, a2, 5
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        addi t0, t2, \i
        mul t0, t0, t3
        fmv.w.x f\i, t0
        .endr
        "#,
        "addi t0, a2, 0x20",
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
        r#"
        li t3, 0x00050007
        slli t2, a2, 5
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        fmv.x.w t0, f\i
        addi t1, t2, \i
        mul t1, t1, t3
        li a0, 32+\i
        bne t0, t1, 6f
        .endr
        "#,
        "csrr t0, fcsr",
        "addi t1, a2, 0x20",
        "bne t0, t1, 3f",
        "mv a0, a2",
        "ret",
        "3: li a0, 0",
        "6: ret",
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
        // Vary each 16-bit part with both the Unit and the register number.
        r#"
        li t3, 0x0001000300050007
        slli t2, a2, 5
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        addi t0, t2, \i
        mul t0, t0, t3
        fmv.d.x f\i, t0
        .endr
        "#,
        "addi t0, a2, 0x20",
        "csrw fcsr, t0",
        // Fill every byte before reducing VL. Tail bytes and the prefix
        // before vstart still belong to the suspended register image.
        r#"
        vsetvli t0, zero, e8, m1, ta, ma
        slli t2, a2, 5
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        addi t1, t2, \i
        vid.v v\i
        vadd.vx v\i, v\i, t1
        .endr
        sub t0, t0, a2
        andi t1, a2, 3
        slli t1, t1, 6
        vsetvl zero, t0, t1
        xori t0, a2, 4
        csrw vcsr, t0
        csrw vstart, a2
        "#,
        ".global limen_test_extension_combined_begin",
        "limen_test_extension_combined_begin:",
        "csrsi sstatus, 2",
        "2: la t0, {observed}",
        "ld t1, 0(t0)",
        "bltu t1, a2, 2b",
        "csrci sstatus, 2",
        ".global limen_test_extension_combined_end",
        "limen_test_extension_combined_end:",
        r#"
        li t3, 0x0001000300050007
        slli t2, a2, 5
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        fmv.x.d t0, f\i
        addi t1, t2, \i
        mul t1, t1, t3
        li a0, 32+\i
        bne t0, t1, 6f
        .endr
        "#,
        "csrr t0, fcsr",
        "addi t1, a2, 0x20",
        "bne t0, t1, 3f",
        // Read all controls before any vector instruction can clear vstart.
        "csrr t0, vstart",
        "bne t0, a2, 3f",
        "csrr t0, vcsr",
        "xori t1, a2, 4",
        "bne t0, t1, 3f",
        "csrr t0, vl",
        "csrr t1, vlenb",
        "sub t2, t1, a2",
        "bne t0, t2, 3f",
        "csrr t0, vtype",
        "andi t2, a2, 3",
        "slli t2, t2, 6",
        "bne t0, t2, 3f",
        // Inspect each register independently of the provider's eight-register
        // transfers. The two fixtures need one 16- or 32-byte stack slot.
        r#"
        csrw vstart, zero
        sub sp, sp, t1
        slli t2, a2, 5
        .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
        vs1r.v v\i, (sp)
        li a0, 64+\i
        addi t3, t2, \i
        li t4, 0
        4: add t5, sp, t4
        lbu t0, 0(t5)
        add t5, t3, t4
        bne t0, t5, 5f
        addi t4, t4, 1
        bltu t4, t1, 4b
        .endr
        add sp, sp, t1
        "#,
        "mv a0, a2",
        "ret",
        "5: add sp, sp, t1",
        "slli t4, t4, 8",
        "or a0, a0, t4",
        "6: ret",
        "3: li a0, 0",
        "ret",
        ".option pop",
        observed = sym OBSERVED,
    );
}
