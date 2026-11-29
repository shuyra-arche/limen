//! Actual VLEN-dependent vector image and native control fields.

use core::arch::{asm, global_asm};

use crate::metal::processor::treaty::{ProcessorId, extension::Preservation};

use super::{Component, Group};

pub(super) unsafe fn vlenb() -> usize {
    let bytes: usize;
    // The caller has qualified full V and the masked, extension-Off prefix.
    // This CSR-only probe does not read or write any vector register.
    unsafe {
        asm!(
            "csrs sstatus, {mask}",
            "csrr {bytes}, 0xc22",
            "csrc sstatus, {mask}",
            mask = in(reg) 0x600usize,
            bytes = out(reg) bytes,
            options(nostack),
        );
    }
    bytes
}

pub(super) fn component(processor: ProcessorId, bytes: usize) -> Option<Component> {
    if !(16..=8192).contains(&bytes) || !bytes.is_power_of_two() {
        return None;
    }
    Some(Component {
        group: Group::Vector,
        processor,
        // vl, vtype, vstart, vcsr, then all 32 registers.
        words: 4 + 4 * bytes,
        initialize: limen_vector_initialize,
        install: limen_vector_install,
        preserve: limen_vector_preserve,
    })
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
    slli t0, t0, 2
    addi t0, t0, 4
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
    slli t1, t0, 2
    addi t1, t1, 4
    bne a1, t1, 8f
    slli t0, t0, 3
    addi t2, a0, 32
    csrw vstart, zero
    vl8re8.v v0, (t2)
    add t2, t2, t0
    vl8re8.v v8, (t2)
    add t2, t2, t0
    vl8re8.v v16, (t2)
    add t2, t2, t0
    vl8re8.v v24, (t2)
    ld t0, 0(a0)
    ld t1, 8(a0)
    vsetvl zero, t0, t1
    ld t0, 24(a0)
    csrw vcsr, t0
    ld t0, 16(a0)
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
    slli t1, t2, 2
    addi t1, t1, 4
    bne a1, t1, 9f
    li t1, 2
    beq t0, t1, 8f
    csrr t0, vl
    sd t0, 0(a0)
    csrr t0, vtype
    sd t0, 8(a0)
    csrr t0, vstart
    sd t0, 16(a0)
    csrr t0, vcsr
    sd t0, 24(a0)
    csrw vstart, zero
    slli t2, t2, 3
    addi t1, a0, 32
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
    retained = const Preservation::Retained as usize,
    required = const Preservation::Required as usize,
);
