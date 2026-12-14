//! Full FLEN-dependent floating register file and FCSR.

use super::component::layout::{Preservation, Registers};
use core::{
    arch::{global_asm, naked_asm},
    mem::offset_of,
};

// The native width is fixed by the admitted Hart. The final FCSR slot
// always occupies a full word, including on a single-precision Hart.
#[repr(C)]
struct Image<T> {
    registers: [T; 32],
    fcsr: u64,
}

pub(super) const SINGLE_WORDS: usize = size_of::<Image<u32>>() / size_of::<u64>();
pub(super) const DOUBLE_WORDS: usize = size_of::<Image<u64>>() / size_of::<u64>();

pub(super) const SINGLE: Registers = Registers {
    initialize: initialize_single,
    install: limen_single_install,
    preserve: limen_single_preserve,
};

pub(super) const DOUBLE: Registers = Registers {
    initialize: initialize_double,
    install: limen_double_install,
    preserve: limen_double_preserve,
};

// Both layouts have zero data and zero FCSR, with the actual FLEN used
// by the existing installer. This is shared read-only initial data.
static INITIAL: [u64; DOUBLE_WORDS] = [0; DOUBLE_WORDS];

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

.macro limen_float_registers op, stride
    .irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    \op f\i, \stride*\i(a0)
    .endr
.endm

.macro limen_float_image name, load, store, stride, words, csr
.balign 4
.globl limen_\name\()_install
.type limen_\name\()_install, @function
limen_\name\()_install:
    li t0, \words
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
    limen_float_registers \load, \stride
    ld t0, \csr(a0)
    csrw fcsr, t0
    li t0, 0x6000
    csrc sstatus, t0
    li t0, 0x4000
    csrs sstatus, t0
    li a0, 1
    ret
9:  li a0, 0
    ret
.size limen_\name\()_install, .-limen_\name\()_install

.balign 4
.globl limen_\name\()_preserve
.type limen_\name\()_preserve, @function
limen_\name\()_preserve:
    li t0, \words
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
    limen_float_registers \store, \stride
    csrr t0, fcsr
    sd t0, \csr(a0)
    li a0, {required}
    j 7f
8:  li a0, {retained}
7:  li t0, 0x6000
    csrc sstatus, t0
    ret
9:  li a0, 0
    ret
.size limen_\name\()_preserve, .-limen_\name\()_preserve
.endm

limen_float_image single, flw, fsw, {single_stride}, {single_words}, {single_csr}
limen_float_image double, fld, fsd, {double_stride}, {double_words}, {double_csr}
.purgem limen_float_image
.purgem limen_float_registers
"#,
    single_stride = const size_of::<u32>(),
    single_words = const SINGLE_WORDS,
    single_csr = const offset_of!(Image<u32>, fcsr),
    double_stride = const size_of::<u64>(),
    double_words = const DOUBLE_WORDS,
    double_csr = const offset_of!(Image<u64>, fcsr),
    retained = const Preservation::Retained as usize,
    required = const Preservation::Required as usize,
);
