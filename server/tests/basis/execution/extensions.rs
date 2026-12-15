//! Real Unit-owned supplies and native multi-component handoff.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
};
use guest::execution::Resident;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::occupancy::Error as OccupancyError;
use metal_riscv64::processor::execution::component::{
    Body, Component, Floating, Image, Pause, Preservation, Segment,
};

use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use metal::processor::treaty::RuntimeEntry;

use {
    limen_server::{
        basis::{
            room::{Admissions, Occupancy, Participants},
            unit::{End, Lifecycle, Stacks, UnitRecord},
        },
        entry::boot::Boot,
    },
    metal::processor::treaty::{Dispatchers, extension::Supply},
};

static mut STACKS: Stacks = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; 2] = [const { Stack::new() }; 2];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();

struct Material {
    floating: [u64; 33],
    vector: [u64; 132],
    segment: MaybeUninit<Segment<'static>>,
    supply: MaybeUninit<Supply>,
}

impl Material {
    const fn new() -> Self {
        Self {
            floating: [u64::MAX; 33],
            vector: [u64::MAX; 132],
            segment: MaybeUninit::uninit(),
            supply: MaybeUninit::uninit(),
        }
    }

    /// Supply and all its storage are separate, resident, and used once
    /// for construction. Reuse is controlled only by the Unit's lease.
    unsafe fn prepare(
        material: *mut Self,
        boot: &Boot<'_>,
        shape: Floating,
        vlenb: Option<usize>,
        seed: usize,
    ) -> &'static Supply {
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
        let vector = vlenb.map(|bytes| {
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
        let segment = unsafe { Segment::new(floating, vector, body, seed) }.unwrap();
        let stored = unsafe { (&mut *(&raw mut (*material).segment)).write(segment) };
        unsafe { (&mut *(&raw mut (*material).supply)).write(stored.supply()) }
    }
}

static mut FIRST: Material = Material::new();
static mut SECOND: Material = Material::new();

struct Initial {
    execution: &'static Resident,
    first: &'static Supply,
    second: &'static Supply,
    vector: bool,
    complete: fn() -> !,
}

pub fn check(mut boot: Boot<'_>, shape: Floating, vlenb: Option<usize>, complete: fn() -> !) -> ! {
    let first = unsafe { Material::prepare(&raw mut FIRST, &boot, shape, vlenb, 11) };
    let second = unsafe { Material::prepare(&raw mut SECOND, &boot, shape, vlenb, 29) };
    let execution = Resident::new(
        boot.take_major().unwrap(),
        boot.terminal(),
        KernelProfile::Direct,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let execution = unsafe { (&mut *(&raw mut EXECUTION)).write(execution) };
    let initial = Initial {
        execution,
        first,
        second,
        vector: vlenb.is_some(),
        complete,
    };
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(schedule, initial)) };
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher");
}

fn ordinary_extensions_off() {
    let bits: usize;
    unsafe { asm!("csrr {}, sstatus", out(reg) bits, options(nostack, nomem)) };
    assert_eq!(bits & ((3 << 13) | (3 << 9) | 2), 0);
}

fn schedule(initial: &'static Initial) -> ! {
    let execution = initial.execution;
    participation::attach(&execution.room, &execution.dispatchers).unwrap();
    let first = unsafe {
        limen_server::cross::founding::create_segment(&execution.units, work, initial.first, None)
    }
    .unwrap();
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_segment(
                &execution.units,
                work,
                initial.first,
                None,
            )
        },
        Err(FoundingError::Busy)
    );

    // Failed Unit construction must release the original supply claim.
    let filler =
        unsafe { limen_server::cross::founding::create(&execution.units, unused) }.unwrap();
    assert_eq!(
        unsafe {
            limen_server::cross::founding::create_segment(
                &execution.units,
                work,
                initial.second,
                None,
            )
        },
        Err(FoundingError::Capacity)
    );
    ending::stop_dormant(&execution.units, &execution.room, filler).unwrap();
    ending::finish_end(&execution.units, &execution.room, filler).unwrap();
    assert_eq!(execution.units.reap(filler), Ok(End::Cancelled));

    let second = unsafe {
        limen_server::cross::founding::create_segment(&execution.units, work, initial.second, None)
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, first).unwrap();
    admission::submit(&execution.units, &execution.room, second).unwrap();

    let rounds = if initial.vector { 5 } else { 3 };
    for round in 0..rounds {
        for (unit, supply) in [(first, initial.first), (second, initial.second)] {
            let occupancy = occupancy_entry::enter(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                execution.terminal,
            )
            .unwrap()
            .expect("original ready Unit");
            assert_eq!(occupancy.unit(), unit);
            ordinary_extensions_off();
            assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
            assert_eq!(
                unsafe {
                    limen_server::cross::founding::create_segment(
                        &execution.units,
                        work,
                        supply,
                        None,
                    )
                },
                Err(FoundingError::Busy)
            );
            if round + 1 < rounds {
                assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
            }
            occupancy_leave::vacate(
                &execution.units,
                &execution.room,
                &execution.dispatchers,
                occupancy,
            )
            .unwrap();
        }
    }

    for (unit, value, supply) in [(first, 11, initial.first), (second, 29, initial.second)] {
        assert_eq!(
            unsafe {
                limen_server::cross::founding::create_segment(&execution.units, work, supply, None)
            },
            Err(FoundingError::Busy)
        );
        ending::finish_end(&execution.units, &execution.room, unit).unwrap();
        assert_eq!(execution.units.reap(unit), Ok(End::Returned { value }));
    }
    assert!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        )
        .unwrap()
        .is_none()
    );

    // A new generation takes the exact old supply only after settled End.
    // The native body checks the initial values before its first write.
    let reused = unsafe {
        limen_server::cross::founding::create_segment(&execution.units, work, initial.first, None)
    }
    .unwrap();
    assert_ne!(first, reused);
    admission::submit(&execution.units, &execution.room, reused).unwrap();
    for _ in 0..rounds {
        let occupancy = occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupancy.unit(), reused);
        ordinary_extensions_off();
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupancy,
        )
        .unwrap();
    }
    ending::finish_end(&execution.units, &execution.room, reused).unwrap();
    assert_eq!(
        execution.units.reap(reused),
        Ok(End::Returned { value: 11 })
    );
    assert!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        )
        .unwrap()
        .is_none()
    );
    (initial.complete)()
}

fn unused(_: &mut Current) -> u64 {
    panic!("dormant capacity filler was entered")
}

fn work(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.allow_stop_in(1..2) },
        Err(OccupancyError::Unsupported)
    );
    let value = unsafe { current.run_segment() }.unwrap();
    ordinary_extensions_off();
    value as u64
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
        // A retired supply must never expose the previous Unit's bits.
        "fmv.x.w t0, f0",
        "bnez t0, 2f",
        "csrr t0, fcsr",
        "bnez t0, 2f",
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
        "mv a0, s2",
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
unsafe extern "C" fn combined(_window: *mut (), _pause: Pause, _seed: usize) -> usize {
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
        // Verify actual initial FP and vector state on every generation.
        "fmv.x.d t0, f0",
        "bnez t0, 2f",
        "csrr t0, fcsr",
        "bnez t0, 2f",
        "csrr t0, vl",
        "bnez t0, 2f",
        "csrr t0, vcsr",
        "bnez t0, 2f",
        "csrr t0, vstart",
        "bnez t0, 2f",
        "vsetvli t0, zero, e8, m1, ta, ma",
        "vmv.x.s t0, v0",
        "bnez t0, 2f",
        "vmv.x.s t0, v31",
        "bnez t0, 2f",
        // Both groups Dirty.
        "fmv.d.x f0, s2",
        "addi t0, s2, 1",
        "fmv.d.x f8, t0",
        "addi t0, s2, 2",
        "fmv.d.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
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
        "li t0, {both_required}",
        "bne a0, t0, 2f",
        // Change only Floating. Vector must retain the original snapshot.
        "addi t0, s2, 3",
        "fmv.d.x f8, t0",
        "li t0, 0x22",
        "csrw fcsr, t0",
        "mv a0, s0",
        "jalr s1",
        "li t0, {floating_required}",
        "bne a0, t0, 2f",
        // Change only Vector. Floating must retain its original snapshot.
        "csrr t0, vstart",
        "li t1, 1",
        "bne t0, t1, 2f",
        "csrw vstart, zero",
        "addi t0, s2, 4",
        "vmv.v.x v8, t0",
        "li t0, 1",
        "csrw vstart, t0",
        "mv a0, s0",
        "jalr s1",
        "li t0, {vector_required}",
        "bne a0, t0, 2f",
        // Neither group has changed since the preceding restore.
        "mv a0, s0",
        "jalr s1",
        "li t0, {both_retained}",
        "bne a0, t0, 2f",
        "fmv.x.d t0, f0",
        "bne t0, s2, 2f",
        "fmv.x.d t0, f8",
        "addi t1, s2, 3",
        "bne t0, t1, 2f",
        "fmv.x.d t0, f31",
        "addi t1, s2, 2",
        "bne t0, t1, 2f",
        "csrr t0, fcsr",
        "li t1, 0x22",
        "bne t0, t1, 2f",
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
        "addi t1, s2, 4",
        "bne t0, t1, 2f",
        "vmv.x.s t0, v31",
        "addi t1, s2, 2",
        "bne t0, t1, 2f",
        "mv a0, s2",
        "j 3f",
        "2: li a0, 0",
        "3: ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        ".option pop",
        both_required = const (Preservation::Required as usize) * 0x11,
        floating_required = const (Preservation::Required as usize)
            | ((Preservation::Retained as usize) << 4),
        vector_required = const (Preservation::Retained as usize)
            | ((Preservation::Required as usize) << 4),
        both_retained = const (Preservation::Retained as usize) * 0x11,
    );
}
