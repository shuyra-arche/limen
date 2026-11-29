//! Full FLEN-dependent floating register file and FCSR.

use core::arch::{global_asm, naked_asm};

use crate::metal::processor::treaty::{ProcessorId, extension::Preservation};

use super::{Component, Group};

/// The actual floating register width, not the instruction's operand width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Floating {
    Single,
    Double,
}

impl Floating {
    pub(super) const fn component(self, processor: ProcessorId) -> Component {
        match self {
            Self::Single => Component {
                group: Group::Floating,
                processor,
                words: 17,
                initialize: initialize_single,
                install: limen_single_install,
                preserve: limen_single_preserve,
            },
            Self::Double => Component {
                group: Group::Floating,
                processor,
                words: 33,
                initialize: initialize_double,
                install: limen_double_install,
                preserve: limen_double_preserve,
            },
        }
    }
}

// Both layouts have zero data and zero FCSR, with the actual FLEN used
// by the existing installer. This is shared read-only initial data.
static INITIAL: [u64; 33] = [0; 33];

#[unsafe(naked)]
unsafe extern "C" fn initialize_single(_words: usize) -> usize {
    naked_asm!(
        "mv a1, a0",
        "lla a0, {initial}",
        "tail {install}",
        initial = sym INITIAL,
        install = sym limen_single_install,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn initialize_double(_words: usize) -> usize {
    naked_asm!(
        "mv a1, a0",
        "lla a0, {initial}",
        "tail {install}",
        initial = sym INITIAL,
        install = sym limen_double_install,
    );
}

unsafe extern "C" {
    fn limen_single_install(material: *const u64, words: usize) -> usize;
    fn limen_single_preserve(material: *mut u64, words: usize) -> usize;
    fn limen_double_install(material: *const u64, words: usize) -> usize;
    fn limen_double_preserve(material: *mut u64, words: usize) -> usize;
}

// The initialized snapshot is the exact material previously installed.
// FCSR occupies the final u64; upper bits are zero on a native capture.
// Only the assembly owner calls these boundaries with floating state live.
global_asm!(
    r#"
.section .text.execution,"ax"

.balign 4
.globl limen_single_install
.type limen_single_install, @function
limen_single_install:
    li t0, 17
    bne a1, t0, 9f
    andi t0, a0, 7
    bnez t0, 9f
    csrr t0, sstatus
    andi t1, t0, 2
    bnez t1, 9f
    srli t0, t0, 13
    andi t0, t0, 3
    bnez t0, 9f
    li t0, 0x6000
    csrs sstatus, t0
    flw f0, 0(a0)
    flw f1, 4(a0)
    flw f2, 8(a0)
    flw f3, 12(a0)
    flw f4, 16(a0)
    flw f5, 20(a0)
    flw f6, 24(a0)
    flw f7, 28(a0)
    flw f8, 32(a0)
    flw f9, 36(a0)
    flw f10, 40(a0)
    flw f11, 44(a0)
    flw f12, 48(a0)
    flw f13, 52(a0)
    flw f14, 56(a0)
    flw f15, 60(a0)
    flw f16, 64(a0)
    flw f17, 68(a0)
    flw f18, 72(a0)
    flw f19, 76(a0)
    flw f20, 80(a0)
    flw f21, 84(a0)
    flw f22, 88(a0)
    flw f23, 92(a0)
    flw f24, 96(a0)
    flw f25, 100(a0)
    flw f26, 104(a0)
    flw f27, 108(a0)
    flw f28, 112(a0)
    flw f29, 116(a0)
    flw f30, 120(a0)
    flw f31, 124(a0)
    ld t0, 128(a0)
    csrw fcsr, t0
    li t0, 0x6000
    csrc sstatus, t0
    li t0, 0x4000
    csrs sstatus, t0
    li a0, 1
    ret
9:  li a0, 0
    ret
.size limen_single_install, .-limen_single_install

.balign 4
.globl limen_single_preserve
.type limen_single_preserve, @function
limen_single_preserve:
    li t0, 17
    bne a1, t0, 9f
    andi t0, a0, 7
    bnez t0, 9f
    csrr t0, sstatus
    andi t1, t0, 2
    bnez t1, 9f
    srli t0, t0, 13
    andi t0, t0, 3
    li t1, 2
    beq t0, t1, 8f
    li t1, 3
    bne t0, t1, 9f
    fsw f0, 0(a0)
    fsw f1, 4(a0)
    fsw f2, 8(a0)
    fsw f3, 12(a0)
    fsw f4, 16(a0)
    fsw f5, 20(a0)
    fsw f6, 24(a0)
    fsw f7, 28(a0)
    fsw f8, 32(a0)
    fsw f9, 36(a0)
    fsw f10, 40(a0)
    fsw f11, 44(a0)
    fsw f12, 48(a0)
    fsw f13, 52(a0)
    fsw f14, 56(a0)
    fsw f15, 60(a0)
    fsw f16, 64(a0)
    fsw f17, 68(a0)
    fsw f18, 72(a0)
    fsw f19, 76(a0)
    fsw f20, 80(a0)
    fsw f21, 84(a0)
    fsw f22, 88(a0)
    fsw f23, 92(a0)
    fsw f24, 96(a0)
    fsw f25, 100(a0)
    fsw f26, 104(a0)
    fsw f27, 108(a0)
    fsw f28, 112(a0)
    fsw f29, 116(a0)
    fsw f30, 120(a0)
    fsw f31, 124(a0)
    csrr t0, fcsr
    sd t0, 128(a0)
    li a0, {required}
    j 7f
8:  li a0, {retained}
7:  li t0, 0x6000
    csrc sstatus, t0
    ret
9:  li a0, 0
    ret
.size limen_single_preserve, .-limen_single_preserve


.balign 4
.globl limen_double_install
.type limen_double_install, @function
limen_double_install:
    li t0, 33
    bne a1, t0, 9f
    andi t0, a0, 7
    bnez t0, 9f
    csrr t0, sstatus
    andi t1, t0, 2
    bnez t1, 9f
    srli t0, t0, 13
    andi t0, t0, 3
    bnez t0, 9f
    li t0, 0x6000
    csrs sstatus, t0
    fld f0, 0(a0)
    fld f1, 8(a0)
    fld f2, 16(a0)
    fld f3, 24(a0)
    fld f4, 32(a0)
    fld f5, 40(a0)
    fld f6, 48(a0)
    fld f7, 56(a0)
    fld f8, 64(a0)
    fld f9, 72(a0)
    fld f10, 80(a0)
    fld f11, 88(a0)
    fld f12, 96(a0)
    fld f13, 104(a0)
    fld f14, 112(a0)
    fld f15, 120(a0)
    fld f16, 128(a0)
    fld f17, 136(a0)
    fld f18, 144(a0)
    fld f19, 152(a0)
    fld f20, 160(a0)
    fld f21, 168(a0)
    fld f22, 176(a0)
    fld f23, 184(a0)
    fld f24, 192(a0)
    fld f25, 200(a0)
    fld f26, 208(a0)
    fld f27, 216(a0)
    fld f28, 224(a0)
    fld f29, 232(a0)
    fld f30, 240(a0)
    fld f31, 248(a0)
    ld t0, 256(a0)
    csrw fcsr, t0
    li t0, 0x6000
    csrc sstatus, t0
    li t0, 0x4000
    csrs sstatus, t0
    li a0, 1
    ret
9:  li a0, 0
    ret
.size limen_double_install, .-limen_double_install

.balign 4
.globl limen_double_preserve
.type limen_double_preserve, @function
limen_double_preserve:
    li t0, 33
    bne a1, t0, 9f
    andi t0, a0, 7
    bnez t0, 9f
    csrr t0, sstatus
    andi t1, t0, 2
    bnez t1, 9f
    srli t0, t0, 13
    andi t0, t0, 3
    li t1, 2
    beq t0, t1, 8f
    li t1, 3
    bne t0, t1, 9f
    fsd f0, 0(a0)
    fsd f1, 8(a0)
    fsd f2, 16(a0)
    fsd f3, 24(a0)
    fsd f4, 32(a0)
    fsd f5, 40(a0)
    fsd f6, 48(a0)
    fsd f7, 56(a0)
    fsd f8, 64(a0)
    fsd f9, 72(a0)
    fsd f10, 80(a0)
    fsd f11, 88(a0)
    fsd f12, 96(a0)
    fsd f13, 104(a0)
    fsd f14, 112(a0)
    fsd f15, 120(a0)
    fsd f16, 128(a0)
    fsd f17, 136(a0)
    fsd f18, 144(a0)
    fsd f19, 152(a0)
    fsd f20, 160(a0)
    fsd f21, 168(a0)
    fsd f22, 176(a0)
    fsd f23, 184(a0)
    fsd f24, 192(a0)
    fsd f25, 200(a0)
    fsd f26, 208(a0)
    fsd f27, 216(a0)
    fsd f28, 224(a0)
    fsd f29, 232(a0)
    fsd f30, 240(a0)
    fsd f31, 248(a0)
    csrr t0, fcsr
    sd t0, 256(a0)
    li a0, {required}
    j 7f
8:  li a0, {retained}
7:  li t0, 0x6000
    csrc sstatus, t0
    ret
9:  li a0, 0
    ret
.size limen_double_preserve, .-limen_double_preserve

"#,
    retained = const Preservation::Retained as usize,
    required = const Preservation::Required as usize,
);
