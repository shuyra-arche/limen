//! Two real Units alternate while their native component state is suspended.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
};

use kernel::{
    basis::{
        execution::{Current, Execution, KernelBinding, RuntimeEntry},
        room::{Occupancy, Participants},
        unit::{End, Lifecycle, Stacks, UnitRecord},
    },
    entry::boot::Boot,
    metal::processor::treaty::{
        Dispatchers,
        extension::{Body, Component, Floating, Pause, Preservation, Segment},
    },
};

static mut STACKS: Stacks = Stacks::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = Dispatchers::new();
static mut EXECUTION: MaybeUninit<Execution> = MaybeUninit::uninit();
static mut RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();

struct Shapes {
    floating: Component,
    body: Body,
    vector: Option<Component>,
}

struct Images {
    floating: [u64; 33],
    vector: [u64; 132],
}

impl Images {
    const fn new() -> Self {
        Self {
            floating: [0; 33],
            vector: [0; 132],
        }
    }
}

static mut SHAPES: MaybeUninit<Shapes> = MaybeUninit::uninit();
static mut FIRST: Images = Images::new();
static mut SECOND: Images = Images::new();

struct Initial {
    execution: &'static Execution,
    vector: bool,
    complete: fn() -> !,
}

pub fn check(mut boot: Boot<'_>, shape: Floating, vlenb: Option<usize>, complete: fn() -> !) -> ! {
    let (actual, floating) = unsafe { Component::floating(boot.riscv_cpus()) }.unwrap();
    assert_eq!(actual, shape);
    let body: Body = match shape {
        Floating::Single => single,
        Floating::Double => double,
    };
    let vector = vlenb.map(|bytes| {
        let component = unsafe { Component::vector(boot.riscv_cpus()) }.unwrap();
        assert_eq!(component.words(), 4 + 4 * bytes);
        component
    });
    unsafe {
        (&mut *(&raw mut SHAPES)).write(Shapes {
            floating,
            body,
            vector,
        })
    };
    let execution = Execution::new(
        boot.take_major().unwrap(),
        boot.terminal(),
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let execution = unsafe { (&mut *(&raw mut EXECUTION)).write(execution) };
    let initial = Initial {
        execution,
        vector: vlenb.is_some(),
        complete,
    };
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(schedule, initial)) };
    unsafe { execution.run(entry) }.expect("resident dispatcher");
}

fn ordinary_extensions_off() {
    let bits: usize;
    unsafe { asm!("csrr {}, sstatus", out(reg) bits, options(nostack, nomem)) };
    assert_eq!(bits & ((3 << 13) | (3 << 9) | 2), 0);
}

fn schedule(initial: &'static Initial) -> ! {
    let execution = initial.execution;
    execution.attach().unwrap();
    let first = unsafe { execution.create(first) }.unwrap();
    let second = unsafe { execution.create(second) }.unwrap();
    execution.submit(first).unwrap();
    execution.submit(second).unwrap();

    let rounds = if initial.vector { 5 } else { 3 };
    for round in 0..rounds {
        for unit in [first, second] {
            let occupancy = execution.enter().unwrap().expect("original ready Unit");
            assert_eq!(occupancy.unit(), unit);
            // Rust and the dispatcher may only run after closing FS/VS.
            ordinary_extensions_off();
            assert_eq!(execution.pending_leave(), Ok(Some(occupancy)));
            if round + 1 < rounds {
                assert_eq!(execution.lifecycle(unit), Ok(Lifecycle::Live));
            }
            execution.vacate(occupancy).unwrap();
        }
    }

    for (unit, value) in [(first, 11), (second, 29)] {
        execution.finish_end(unit).unwrap();
        assert_eq!(execution.reap(unit), Ok(End::Returned { value }));
    }
    assert!(execution.enter().unwrap().is_none());
    (initial.complete)()
}

fn first(current: &mut Current) -> u64 {
    // Each resident image is leased only by its one original Unit.
    work(current, unsafe { &mut *(&raw mut FIRST) }, 11)
}

fn second(current: &mut Current) -> u64 {
    work(current, unsafe { &mut *(&raw mut SECOND) }, 29)
}

fn work(current: &mut Current, images: &mut Images, seed: usize) -> u64 {
    let shapes = unsafe { (&*(&raw const SHAPES)).assume_init_ref() };
    let words = shapes.floating.words();
    {
        let mut segment = unsafe {
            Segment::new(
                &shapes.floating,
                &mut images.floating[..words],
                shapes.body,
                seed,
            )
        }
        .unwrap();
        let (value, _) = unsafe { current.run_segment(&mut segment) }.unwrap();
        assert_eq!(value, 1, "floating continuation");
    }
    assert_eq!(images.floating[0], seed as u64);
    assert_eq!(images.floating[words - 1], 0x21);
    ordinary_extensions_off();

    if let Some(component) = &shapes.vector {
        let words = component.words();
        {
            let mut segment = unsafe {
                Segment::new(component, &mut images.vector[..words], vector, seed)
            }
            .unwrap();
            let (value, _) = unsafe { current.run_segment(&mut segment) }.unwrap();
            assert_eq!(value, 1, "vector continuation");
        }
        assert_eq!(images.vector[4], 0x0101_0101_0101_0101 * seed as u64);
        assert_eq!(
            images.vector[words - 1],
            0x0101_0101_0101_0101 * (seed + 2) as u64
        );
        assert_eq!(images.vector[2], 0);
        assert_eq!(images.vector[3], 5);
        ordinary_extensions_off();
    }
    seed as u64
}

#[unsafe(naked)]
unsafe extern "C" fn single(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        "addi sp, sp, -32",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "mv s0, a0",
        "mv s1, a1",
        "mv s2, a2",
        "fmv.w.x f0, s2",
        "addi t0, s2, 1",
        "fmv.w.x f8, t0",
        "addi t0, s2, 2",
        "fmv.w.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        "mv a0, s0",
        "jalr s1",
        "li t0, {required}",
        "bne a0, t0, 2f",
        // The newly installed snapshot has not been changed in this round.
        "mv a0, s0",
        "jalr s1",
        "li t0, {retained}",
        "bne a0, t0, 2f",
        "fmv.x.w t0, f0",
        "bne t0, s2, 2f",
        "fmv.x.w t0, f8",
        "addi t1, s2, 1",
        "bne t0, t1, 2f",
        "fmv.x.w t0, f31",
        "addi t1, s2, 2",
        "bne t0, t1, 2f",
        "csrr t0, fcsr",
        "li t1, 0x21",
        "bne t0, t1, 2f",
        "li a0, 1",
        "j 3f",
        "2: li a0, 0",
        "3: ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        required = const Preservation::Required as usize,
        retained = const Preservation::Retained as usize,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn double(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
    naked_asm!(
        "addi sp, sp, -32",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "mv s0, a0",
        "mv s1, a1",
        "mv s2, a2",
        "fmv.d.x f0, s2",
        "addi t0, s2, 1",
        "fmv.d.x f8, t0",
        "addi t0, s2, 2",
        "fmv.d.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        "mv a0, s0",
        "jalr s1",
        "li t0, {required}",
        "bne a0, t0, 2f",
        // The newly installed snapshot has not been changed in this round.
        "mv a0, s0",
        "jalr s1",
        "li t0, {retained}",
        "bne a0, t0, 2f",
        "fmv.x.d t0, f0",
        "bne t0, s2, 2f",
        "fmv.x.d t0, f8",
        "addi t1, s2, 1",
        "bne t0, t1, 2f",
        "fmv.x.d t0, f31",
        "addi t1, s2, 2",
        "bne t0, t1, 2f",
        "csrr t0, fcsr",
        "li t1, 0x21",
        "bne t0, t1, 2f",
        "li a0, 1",
        "j 3f",
        "2: li a0, 0",
        "3: ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        required = const Preservation::Required as usize,
        retained = const Preservation::Retained as usize,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn vector(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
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
        "mv s2, a2",
        "vsetvli t0, zero, e8, m1, ta, ma",
        "vmv.v.x v0, s2",
        "addi t0, s2, 1",
        "vmv.v.x v8, t0",
        "addi t0, s2, 2",
        "vmv.v.x v31, t0",
        "li t0, 5",
        "csrw vcsr, t0",
        "li t0, 1",
        "csrw vstart, t0",
        "mv a0, s0",
        "jalr s1",
        "li t0, {required}",
        "bne a0, t0, 2f",
        "mv a0, s0",
        "jalr s1",
        "li t0, {retained}",
        "bne a0, t0, 2f",
        "csrr t0, vstart",
        "li t1, 1",
        "bne t0, t1, 2f",
        "csrr t0, vcsr",
        "li t1, 5",
        "bne t0, t1, 2f",
        "csrr t0, vl",
        "csrr t1, vlenb",
        "bne t0, t1, 2f",
        "csrr t0, vtype",
        "li t1, 0xc0",
        "bne t0, t1, 2f",
        "csrw vstart, zero",
        "vmv.x.s t0, v0",
        "bne t0, s2, 2f",
        "vmv.x.s t0, v8",
        "addi t1, s2, 1",
        "bne t0, t1, 2f",
        "vmv.x.s t0, v31",
        "addi t1, s2, 2",
        "bne t0, t1, 2f",
        "li a0, 1",
        "j 3f",
        "2: li a0, 0",
        "3: ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        ".option pop",
        required = const Preservation::Required as usize,
        retained = const Preservation::Retained as usize,
    );
}
