//! Native observations on the same stable stack and vector, across two roots.
use core::arch::{asm, global_asm};

pub(super) unsafe fn finish(root: u64, header: usize, expected: u64, alias: usize) -> ! {
    unsafe {
        asm!("jr {entry}", entry = in(reg) super::STABLE + 0x200,
            in("a0") root, in("a1") header, in("a2") expected, in("a3") alias,
            options(noreturn));
    }
}

/// Probe one exact read fault on the already installed fixture vector.
pub(super) unsafe fn expect_unmapped(address: u64) {
    let probe: extern "C" fn(u64) -> usize = unsafe { core::mem::transmute(super::STABLE + 0x400) };
    assert_eq!(probe(address), 1);
}

global_asm!(
    r#"
    .section .limen.stable.text, "ax", @progbits
    .option push
    .option norvc
    .option norelax
    mv sp, a1
    csrw stvec, a2
    csrr t0, satp
    bne t0, a0, .Lfail
    ld t0, 0(a4)
    bne t0, a5, .Lfail
    // The successor-only leaf must fault while the early root is current.
    li s0, 0
    li t2, {root_only}
    li t3, 13
    la t4, .Lbefore
    ld zero, 0(t2)
.Lbefore:
    li t0, 1
    bne s0, t0, .Lfail
    mv t0, a6
    mv a0, a7
    mv a1, a4
    mv a2, a5
    jr t0

    .balign 256
.Lvector:
    csrr t0, scause
    bne t0, t3, .Lfail
    csrr t0, stval
    bne t0, t2, .Lfail
    csrr t0, sepc
    addi t0, t0, 4
    bne t0, t4, .Lfail
    addi s0, s0, 1
    csrw sepc, t4
    sret

    .balign 512
.Lfinish:
    csrr t0, satp
    bne t0, a0, .Lfail
    csrr t0, stvec
    la t1, .Lvector
    bne t0, t1, .Lfail
    // The high stack region survives and is still the normal call stack.
    li t0, {stack_top}
    bgeu sp, t0, .Lfail
    li t0, {stack_low}
    bltu sp, t0, .Lfail
    ld t0, 0(a1)
    bne t0, a2, .Lfail
    li t0, {root_only}
    ld t0, 0(t0)
    li t1, 0x4c696d656e
    bne t0, t1, .Lfail

    li s0, 0
    li t3, 13
    li t2, {private}
    la t4, .Lprivate
    ld zero, 0(t2)
.Lprivate:
    li t0, 1
    bne s0, t0, .Lfail
    li t2, {guard}
    la t4, .Lguard
    ld zero, 0(t2)
.Lguard:
    li t0, 2
    bne s0, t0, .Lfail
    mv t2, a3
    la t4, .Lalias
    ld zero, 0(t2)
.Lalias:
    li t0, 3
    bne s0, t0, .Lfail
    li t3, 15
    mv t2, a1
    la t4, .Lreadonly
    sd a2, 0(t2)
.Lreadonly:
    li t0, 4
    bne s0, t0, .Lfail
    li t0, 97
    j .Lexit
.Lfail:
    csrr t1, sscratch
    ld sp, 0(t1)
    li t0, 99
.Lexit:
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
1:  wfi
    j 1b
    .option pop

    .balign 1024
.Lguard_probe:
    addi sp, sp, -16
    sd s0, 0(sp)
    li s0, 0
    mv t2, a0
    li t3, 13
    la t4, .Lguard_return
    ld zero, 0(t2)
.Lguard_return:
    mv a0, s0
    ld s0, 0(sp)
    addi sp, sp, 16
    ret

    .section .limen.stable.read, "a", @progbits
    .dword 0x4c696d656e

    .section .limen.stable.stack, "aw", @nobits
    .space 65536
"#,
    root_only = const super::ROOT_ONLY,
    stack_top = const super::STABLE + (3 + super::STACK_PAGES as usize) * 4096,
    stack_low = const super::STABLE + 3 * 4096,
    guard = const super::STABLE + 2 * 4096,
    private = const super::PRIVATE,
);
