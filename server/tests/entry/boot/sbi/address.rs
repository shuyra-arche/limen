//! High-image witness. No calls or references back into the low image.
use core::arch::global_asm;

global_asm!(
    r#"
    .section .limen.stable.text, "ax", @progbits
    .option push
    .option norvc
    .option norelax
    .global limen_stable_entry
limen_stable_entry:
    mv sp, a1
    csrw stvec, a2
    csrr t0, satp
    bne t0, a0, .Lstable_fail
    csrr t0, stvec
    bne t0, a2, .Lstable_fail
    la t0, limen_stable_vector
    bne t0, a2, .Lstable_fail
    auipc t0, 0
    srli t0, t0, 38
    li t1, -1
    srli t1, t1, 38
    bne t0, t1, .Lstable_fail
    ld t0, -8(sp)
    bnez t0, .Lstable_fail
    la t0, .Lstable_value
    ld s1, 0(t0)
    li t0, 0x4c696d656e
    bne t0, s1, .Lstable_fail
    sd s1, -8(sp)
    ld t0, -8(sp)
    bne t0, s1, .Lstable_fail

    // The real admitted firmware header is read via its stable RO translation,
    // not through its old pointer or from the linked image constant.
    ld t0, 0(a4)
    bne t0, a5, .Lstable_fail

    // Exercise the new vector, not only the value in the CSR.
    li s0, 0
    li t3, 13
    li t2, 8192
    sub t2, sp, t2
.Lstack_guard:
    ld zero, 0(t2)
    li t0, 1
    bne s0, t0, .Lstable_fail
    mv t2, a3
.Lmissing_alias:
    ld zero, 0(t2)
    li t0, 2
    bne s0, t0, .Lstable_fail
    li t2, 0x400000
.Lprivate_empty:
    ld zero, 0(t2)
    li t0, 3
    bne s0, t0, .Lstable_fail
    la t2, .Lstable_value
    li t3, 15
.Lreadonly:
    sd s1, 0(t2)
    li t0, 4
    bne s0, t0, .Lstable_fail
    mv t2, a4
.Ldescription_readonly:
    sd a5, 0(t2)
    li t0, 5
    bne s0, t0, .Lstable_fail
    j .Lstable_pass

    .balign 256
    .global limen_stable_vector
limen_stable_vector:
    csrr t0, scause
    bne t0, t3, .Lstable_fail
    csrr t0, stval
    bne t0, t2, .Lstable_fail
    csrr t0, sepc
    la t1, .Lstack_guard
    beq t0, t1, .Lfaulted
    la t1, .Lmissing_alias
    beq t0, t1, .Lfaulted
    la t1, .Lprivate_empty
    beq t0, t1, .Lfaulted
    la t1, .Lreadonly
    beq t0, t1, .Lfaulted
    la t1, .Ldescription_readonly
    bne t0, t1, .Lstable_fail
.Lfaulted:
    addi s0, s0, 1
    addi t0, t0, 4
    csrw sepc, t0
    sret

.Lstable_pass:
    li t0, 97
    j .Lfinish
.Lstable_fail:
    li t0, 99
.Lfinish:
    addi sp, sp, -16
    li t1, 0x20026
    sd t1, 0(sp)
    sd t0, 8(sp)
    li a0, 0x20
    mv a1, sp
    .balign 16
    slli zero, zero, 0x1f
    ebreak
    srai zero, zero, 7
1:
    wfi
    j 1b
    .option pop

    .section .limen.stable.read, "a", @progbits
    .balign 8
.Lstable_value:
    .dword 0x4c696d656e

    .section .limen.stable.stack, "aw", @nobits
    .space 4096
"#
);
