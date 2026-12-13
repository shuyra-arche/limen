//! Native component handoff, outside the integer-only Unit profile.
//! The whole live extension window is assembly-only, masked, and local.

use core::arch::naked_asm;
use metal_riscv64::processor::execution::component::{
    Component, Floating, Install, Preservation, Preserve,
};
use {
    limen_server::entry::boot::Boot,
    metal::processor::description::riscv64::isa::{RiscvExtension, RiscvIsa},
};

const FS: usize = 3 << 13;
const VS: usize = 3 << 9;

// All ordinary Rust calls happen with FS/VS Off. This integer-only probe
// preserves its integer ABI and never passes live extension state to Rust.
// It owns an initialized snapshot and closes the component on success;
// a rejection in this isolated fixture is a failure, never a real Leave.
#[unsafe(naked)]
unsafe extern "C" fn cycle(
    material: *mut u64,
    words: usize,
    install: Install,
    preserve: Preserve,
    alter: unsafe extern "C" fn(usize),
    mask: usize,
) -> usize {
    naked_asm!(
        "addi sp, sp, -64",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "sd s3, 32(sp)",
        "sd s4, 40(sp)",
        "sd s5, 48(sp)",
        "mv s0, a0",
        "mv s1, a1",
        "mv s2, a2",
        "mv s3, a3",
        "mv s4, a4",
        "mv s5, a5",
        // Check the wrong-size rejection before installing anything.
        "addi a1, s1, -1",
        "jalr s2",
        "bnez a0, 3f",
        "mv a0, s0",
        "mv a1, s1",
        "jalr s2",
        "beqz a0, 3f",
        "mv a0, s0",
        "mv a1, s1",
        "jalr s3",
        "li t0, {retained}",
        "bne a0, t0, 3f",
        // Install again and change state using the actual instructions.
        "mv a0, s0",
        "mv a1, s1",
        "jalr s2",
        "beqz a0, 3f",
        "mv a0, s5",
        "jalr s4",
        // A mismatched material extent may not settle the live component.
        "mv a0, s0",
        "addi a1, s1, -1",
        "jalr s3",
        "bnez a0, 3f",
        "mv a0, s0",
        "mv a1, s1",
        "jalr s3",
        "li t0, {required}",
        "bne a0, t0, 3f",
        "csrr t0, sstatus",
        "and t0, t0, s5",
        "bnez t0, 3f",
        "li a0, 1",
        "j 4f",
        // Fatal to this isolated probe, whose local component can be
        // abandoned. Never use this as the production failure path.
        "3: csrc sstatus, s5",
        "li a0, 0",
        "4: ld s5, 48(sp)",
        "ld s4, 40(sp)",
        "ld s3, 32(sp)",
        "ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 64",
        "ret",
        retained = const Preservation::Retained as usize,
        required = const Preservation::Required as usize,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn single(_: usize) {
    naked_asm!(
        "li t0, 0x3f800000",
        "fmv.w.x f0, t0",
        "li t0, 0x40400000",
        "fmv.w.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        "ret",
    );
}

#[unsafe(naked)]
unsafe extern "C" fn double(_: usize) {
    naked_asm!(
        // The F result must be NaN-boxed in the full D register file.
        "li t0, 0x3f800000",
        "fmv.w.x f0, t0",
        "li t0, 0x4008000000000000",
        "fmv.d.x f31, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        "ret",
    );
}

#[unsafe(naked)]
unsafe extern "C" fn vector(_: usize) {
    naked_asm!(
        ".option push",
        ".option arch, +v",
        "vsetvli t0, zero, e8, m1, ta, ma",
        "vmv.v.i v0, 7",
        "vmv.v.i v31, -3",
        "li t0, 5",
        "csrw vcsr, t0",
        // Nonzero vstart must be captured before any whole-register store.
        "li t0, 1",
        "csrw vstart, t0",
        "ret",
        ".option pop",
    );
}

#[unsafe(naked)]
unsafe extern "C" fn mark(mask: usize) {
    naked_asm!("csrs sstatus, a0", "ret");
}

fn transfer(
    component: &Component,
    material: &mut [u64],
    alter: unsafe extern "C" fn(usize),
    mask: usize,
) {
    assert_eq!(material.len(), component.words());
    assert_eq!(
        unsafe {
            cycle(
                material.as_mut_ptr(),
                material.len(),
                component.install(),
                component.preserve(),
                alter,
                mask,
            )
        },
        1
    );
}

fn floating(boot: &Boot<'_>, expected: Floating) {
    let (shape, component) = unsafe { Component::floating(boot.riscv_cpus()) }.unwrap();
    assert_eq!(shape, expected);
    let words = component.words();
    let mut first = [0x4000_0000_4000_0000; 33];
    let mut second = [0x3f00_0000_3f00_0000; 33];
    for (index, word) in first[..words - 1].iter_mut().enumerate() {
        *word |= (index as u64) | ((index as u64) << 32);
    }
    first[words - 1] = 0;
    second[words - 1] = 0x40;
    let original_second = second;
    let mut expected_first = first;
    let alter: unsafe extern "C" fn(usize) = match shape {
        Floating::Single => {
            assert_eq!(words, 17);
            expected_first[0] = (expected_first[0] & 0xffff_ffff_0000_0000) | 0x3f80_0000;
            expected_first[15] = (expected_first[15] & 0xffff_ffff) | 0x4040_0000_0000_0000;
            single
        }
        Floating::Double => {
            assert_eq!(words, 33);
            expected_first[0] = 0xffff_ffff_3f80_0000;
            expected_first[31] = 0x4008_0000_0000_0000;
            double
        }
    };
    expected_first[words - 1] = 0x21;
    transfer(&component, &mut first[..words], alter, FS);
    assert_eq!(first, expected_first);
    transfer(&component, &mut second[..words], mark, FS);
    assert_eq!(second, original_second);
    transfer(&component, &mut first[..words], mark, FS);
    assert_eq!(first, expected_first);
}

fn vectors(boot: &Boot<'_>, bytes: usize) {
    let component = unsafe { Component::vector(boot.riscv_cpus()) }.unwrap();
    let words = component.words();
    assert_eq!(words, 4 + 4 * bytes);
    // This workload provisions only its selected machine's maximum width;
    // the native implementation takes the actual VLENB, not this constant.
    let mut first = [0u64; 132];
    let mut second = [0u64; 132];
    for (index, value) in first[4..words].iter_mut().enumerate() {
        *value = 0x0101_0101_0101_0101 * (1 + (index % 61) as u64);
    }
    for (index, value) in second[4..words].iter_mut().enumerate() {
        *value = 0x0101_0101_0101_0101 * (90 + (index % 61) as u64);
    }
    let mut expected = first;
    let original_second = second;
    expected[0] = bytes as u64;
    expected[1] = 0xc0;
    expected[2] = 1;
    expected[3] = 5;
    expected[4..4 + bytes / 8].fill(0x0707_0707_0707_0707);
    expected[words - bytes / 8..words].fill(0xfdfd_fdfd_fdfd_fdfd);
    transfer(&component, &mut first[..words], vector, VS);
    assert_eq!(first, expected);
    transfer(&component, &mut second[..words], mark, VS);
    assert_eq!(second, original_second);
    transfer(&component, &mut first[..words], mark, VS);
    assert_eq!(first, expected);
}

pub fn check(boot: &Boot<'_>, shape: Floating, vlenb: Option<usize>) {
    let cpu = boot.riscv_cpus().cpu(boot.processor() as u64).unwrap();
    let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
    assert!(isa.has(RiscvExtension::Float));
    assert_eq!(isa.has(RiscvExtension::Double), shape == Floating::Double);
    floating(boot, shape);
    if let Some(bytes) = vlenb {
        assert!(isa.has(RiscvExtension::Vector));
        vectors(boot, bytes);
    } else {
        assert!(unsafe { Component::vector(boot.riscv_cpus()) }.is_none());
    }
}
