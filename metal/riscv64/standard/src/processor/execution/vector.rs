//! Actual VLEN-dependent vector image and native control fields.

use super::component::layout::{Preservation, Registers};
use core::{
    arch::{asm, global_asm},
    mem::offset_of,
};
use metal::processor::execution::riscv64::VS_MASK;

/// The four control words precede 32 whole registers of the local VLENB.
#[repr(C)]
struct Controls {
    vl: u64,
    vtype: u64,
    vstart: u64,
    vcsr: u64,
}

const CONTROL_WORDS: usize = size_of::<Controls>() / size_of::<u64>();
const WORDS_PER_VLENB: usize = 32 / size_of::<u64>();

pub(super) const fn words(vlenb: usize) -> usize {
    CONTROL_WORDS + WORDS_PER_VLENB * vlenb
}

pub(super) const REGISTERS: Registers = Registers {
    initialize: limen_vector_initialize,
    install: limen_vector_install,
    preserve: limen_vector_preserve,
};

pub(super) unsafe fn vlenb() -> usize {
    let bytes: usize;
    // The caller has qualified full V and the masked, extension-Off prefix.
    // This CSR-only probe does not read or write any vector register.
    unsafe {
        asm!(
            "csrs sstatus, {mask}",
            "csrr {bytes}, 0xc22",
            "csrc sstatus, {mask}",
            mask = in(reg) VS_MASK,
            bytes = out(reg) bytes,
            options(nostack),
        );
    }
    bytes
}

unsafe extern "C" {
    fn limen_vector_initialize(words: usize) -> usize;
    fn limen_vector_install(material: *const u64, words: usize) -> usize;
    fn limen_vector_preserve(material: *mut u64, words: usize) -> usize;
}

// Whole-register loads/stores ignore vl/vtype, but do honor vstart. Capture
// the controls before clearing vstart and restore vstart last. Both paths
// check the actual local VLENB before touching the supplied data range.
global_asm!(
    r#"
.section .text.execution,"ax"
.option push
.option arch, +v
.balign 4
.globl limen_vector_initialize
.type limen_vector_initialize, @function
limen_vector_initialize:
    csrr t0, sstatus
    li t1, 0x602
    and t0, t0, t1
    bnez t0, 9f
    li t0, 0x600
    csrs sstatus, t0
    csrr t0, vlenb
    slli t0, t0, {word_shift}
    addi t0, t0, {control_words}
    bne a0, t0, 8f
    csrw vstart, zero
    vsetvli t0, zero, e8, m8, ta, ma
    vmv.v.i v0, 0
    vmv.v.i v8, 0
    vmv.v.i v16, 0
    vmv.v.i v24, 0
    vsetivli zero, 0, e8, m1, tu, mu
    csrw vcsr, zero
    li t0, 0x600
    csrc sstatus, t0
    li t0, 0x400
    csrs sstatus, t0
    li a0, 1
    ret
8:  li t0, 0x600
    csrc sstatus, t0
9:  li a0, 0
    ret
.size limen_vector_initialize, .-limen_vector_initialize

.balign 4
.globl limen_vector_install
.type limen_vector_install, @function
limen_vector_install:
    andi t0, a0, 7
    bnez t0, 9f
    csrr t0, sstatus
    andi t1, t0, 2
    bnez t1, 9f
    srli t0, t0, 9
    andi t0, t0, 3
    bnez t0, 9f
    li t0, 0x600
    csrs sstatus, t0
    csrr t0, vlenb
    slli t1, t0, {word_shift}
    addi t1, t1, {control_words}
    bne a1, t1, 8f
    slli t0, t0, 3
    addi t2, a0, {data}
    csrw vstart, zero
    vl8re8.v v0, (t2)
    add t2, t2, t0
    vl8re8.v v8, (t2)
    add t2, t2, t0
    vl8re8.v v16, (t2)
    add t2, t2, t0
    vl8re8.v v24, (t2)
    ld t0, {vl}(a0)
    ld t1, {vtype}(a0)
    vsetvl zero, t0, t1
    ld t0, {vcsr}(a0)
    csrw vcsr, t0
    ld t0, {vstart}(a0)
    csrw vstart, t0
    li t0, 0x600
    csrc sstatus, t0
    li t0, 0x400
    csrs sstatus, t0
    li a0, 1
    ret
8:  li t0, 0x600
    csrc sstatus, t0
9:  li a0, 0
    ret
.size limen_vector_install, .-limen_vector_install

.balign 4
.globl limen_vector_preserve
.type limen_vector_preserve, @function
limen_vector_preserve:
    andi t0, a0, 7
    bnez t0, 9f
    csrr t0, sstatus
    andi t1, t0, 2
    bnez t1, 9f
    srli t0, t0, 9
    andi t0, t0, 3
    li t1, 2
    beq t0, t1, 6f
    li t1, 3
    bne t0, t1, 9f
6:  csrr t2, vlenb
    slli t1, t2, {word_shift}
    addi t1, t1, {control_words}
    bne a1, t1, 9f
    li t1, 2
    beq t0, t1, 8f
    csrr t0, vl
    sd t0, {vl}(a0)
    csrr t0, vtype
    sd t0, {vtype}(a0)
    csrr t0, vstart
    sd t0, {vstart}(a0)
    csrr t0, vcsr
    sd t0, {vcsr}(a0)
    csrw vstart, zero
    slli t2, t2, 3
    addi t1, a0, {data}
    vs8r.v v0, (t1)
    add t1, t1, t2
    vs8r.v v8, (t1)
    add t1, t1, t2
    vs8r.v v16, (t1)
    add t1, t1, t2
    vs8r.v v24, (t1)
    li a0, {required}
    j 7f
8:  li a0, {retained}
7:  li t0, 0x600
    csrc sstatus, t0
    ret
9:  li a0, 0
    ret
.size limen_vector_preserve, .-limen_vector_preserve
.option pop
"#,
    word_shift = const WORDS_PER_VLENB.ilog2(),
    control_words = const CONTROL_WORDS,
    data = const size_of::<Controls>(),
    vl = const offset_of!(Controls, vl),
    vtype = const offset_of!(Controls, vtype),
    vstart = const offset_of!(Controls, vstart),
    vcsr = const offset_of!(Controls, vcsr),
    retained = const Preservation::Retained as usize,
    required = const Preservation::Required as usize,
);
