//! Hardware-only User mapping witness on the actual owned Sv39 root.
//! It uses a private vector, not the production User entry or Room protocol.

use super::{FORMAT, Fast, PAGE, Tree, extent, read_private};
use core::{
    arch::{global_asm, naked_asm},
    cell::UnsafeCell,
};
use limen_server::metal::{
    memory::mmu::{
        internal::riscv64::{context::Context, map_user_page},
        treaty::LeafAccess,
    },
    platform::boot::treaty::write,
};
use limen_treaty::model::{InternalAddress, PhysicalAddress};

const TEXT: u64 = 0x4000_1000;
const STACK: u64 = 0x4000_3000;

#[repr(C, align(4096))]
struct Stack(UnsafeCell<[u8; PAGE as usize]>);

// The guest reaches this stack only during the masked local witness.
unsafe impl Sync for Stack {}

static USER_STACK: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));

unsafe extern "C" {
    static limen_user_witness: u8;
    static limen_user_witness_store: u8;
    static limen_user_witness_first: u8;
    static limen_user_witness_second: u8;
}

global_asm!(
    r#"
    .pushsection .rodata.limen.user_witness, "a", @progbits
    .balign 4096
    .option push
    .option norvc
    .globl limen_user_witness
limen_user_witness:
    li tp, 0x25
    li gp, 0x37
    li a0, 11
    .globl limen_user_witness_store
limen_user_witness_store:
    sd a0, -8(sp)
    .globl limen_user_witness_first
limen_user_witness_first:
    ecall
    ld a0, -8(sp)
    addi a0, a0, 10
    .globl limen_user_witness_second
limen_user_witness_second:
    ecall
    .option pop
    .balign 4096
    .popsection
"#
);

pub(super) fn map(tree: &mut Tree<'_>) {
    let text = (&raw const limen_user_witness).addr() as u64;
    let stack = USER_STACK.0.get().addr() as u64;
    for (address, physical, access) in [
        (TEXT, text, LeafAccess::ReadExecute),
        (STACK, stack, LeafAccess::ReadWrite),
    ] {
        let leaf = tree.node(0, address);
        tree.node(1, address);
        tree.node(2, address);
        let index = FORMAT.index(InternalAddress::new(address), 0).unwrap();
        // Both frames are exclusively reserved for this image, with
        // supervisor-only original aliases and separated RX/RW User leaves.
        unsafe {
            map_user_page(
                leaf.store,
                leaf.id,
                index,
                extent(physical, physical + PAGE),
                PhysicalAddress::new(physical),
                access,
                Fast,
            )
        }
        .unwrap();
        assert_eq!(
            read_private(leaf.store, leaf.id, index, Fast).unwrap(),
            FORMAT
                .user_page(PhysicalAddress::new(physical), access)
                .unwrap()
        );
    }
    let leaf = tree.find(0, STACK).unwrap();
    let guard = FORMAT.index(InternalAddress::new(STACK - PAGE), 0).unwrap();
    assert_eq!(read_private(leaf.store, leaf.id, guard, Fast).unwrap(), 0);
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Capture {
    cause: usize,
    status: usize,
    pc: usize,
    stack: usize,
    thread: usize,
    marker: usize,
    global: usize,
    root: usize,
}

#[repr(C)]
#[derive(Default)]
struct Observation {
    count: usize,
    captures: [Capture; 2],
}

const _: () = assert!(size_of::<Capture>() == 64);

pub(super) fn check(root: Context) {
    let mut observation = Observation::default();
    let stack = (STACK + PAGE) as usize;
    let text = (&raw const limen_user_witness).addr();
    let first = TEXT as usize + (&raw const limen_user_witness_first).addr() - text;
    let second = TEXT as usize + (&raw const limen_user_witness_second).addr() - text;
    assert_eq!(Context::current(), Some(root));
    // The fixed two-call program, isolated stack and original supervisor
    // mappings stay resident; no supported async source is enabled here.
    unsafe { observe(TEXT as usize, stack, &mut observation) };
    assert_eq!(Context::current(), Some(root));
    assert_eq!(observation.count, 2);
    for (capture, pc, marker) in [
        (observation.captures[0], first, 11),
        (observation.captures[1], second, 21),
    ] {
        assert_eq!(capture.cause, 8);
        assert_eq!(capture.status & (1 << 8), 0, "actual User origin");
        assert_eq!(capture.pc, pc);
        assert_eq!(capture.stack, stack);
        assert_eq!(capture.thread, 0x25);
        assert_eq!(capture.global, 0x37);
        assert_eq!(capture.marker, marker);
        assert_eq!(capture.root as u64, root.bits());
    }
    let kernel_text = (observe as *const ()).addr();
    for pc in [STACK as usize, kernel_text] {
        let mut denied = Observation::default();
        unsafe { observe(pc, stack, &mut denied) };
        assert_eq!(denied.count, 1);
        assert_eq!(denied.captures[0].cause, 12);
        assert_eq!(denied.captures[0].status & (1 << 8), 0);
        assert_eq!(denied.captures[0].pc, pc);
    }
    let mut guard = Observation::default();
    unsafe { observe(TEXT as usize, STACK as usize, &mut guard) };
    assert_eq!(guard.count, 1);
    assert_eq!(guard.captures[0].cause, 15);
    assert_eq!(guard.captures[0].status & (1 << 8), 0);
    assert_eq!(
        guard.captures[0].pc,
        TEXT as usize + (&raw const limen_user_witness_store).addr() - text
    );
    assert_eq!(Context::current(), Some(root));
    write(
        "PASS Sv39 User RX/RW, private trap/return, supervisor RX and NX stack fetch denied, guard store denied\n",
    );
}

/// This witness owns the vector until it returns to the original S stack.
/// It observes only the fixed User program above, not arbitrary continuations.
#[unsafe(naked)]
unsafe extern "C" fn observe(_pc: usize, _stack: usize, _observation: &mut Observation) {
    naked_asm!(
        ".option push",
        ".option norvc",
        "addi sp, sp, -96",
        "sd ra, 0(sp)",
        "sd gp, 8(sp)",
        "sd tp, 16(sp)",
        "csrrci t0, sstatus, 2",
        "sd t0, 24(sp)",
        "csrrw t0, sie, zero",
        "sd t0, 32(sp)",
        "csrr t0, stvec",
        "sd t0, 40(sp)",
        "csrr t0, sepc",
        "sd t0, 48(sp)",
        "csrr t0, scause",
        "sd t0, 56(sp)",
        "csrr t0, stval",
        "sd t0, 64(sp)",
        "csrrw t0, sscratch, sp",
        "sd t0, 72(sp)",
        "sd a2, 80(sp)",
        "lla t0, 2f",
        "csrw stvec, t0",
        "csrw sepc, a0",
        // SPP=U, SPIE=0, and no supervisor access to a User leaf.
        "li t0, 0x40120",
        "csrc sstatus, t0",
        "mv sp, a1",
        "sret",
        ".balign 4",
        "2:",
        "csrrw sp, sscratch, sp",
        "ld t0, 80(sp)",
        "ld t1, 0(t0)",
        "li t2, 2",
        "bgeu t1, t2, 4f",
        "addi t2, t1, 1",
        "sd t2, 0(t0)",
        "slli t1, t1, 6",
        "add t1, t0, t1",
        "csrr t2, scause",
        "sd t2, 8(t1)",
        "csrr t3, sstatus",
        "sd t3, 16(t1)",
        "csrr t4, sepc",
        "sd t4, 24(t1)",
        "csrr t5, sscratch",
        "sd t5, 32(t1)",
        "sd tp, 40(t1)",
        "sd a0, 48(t1)",
        "sd gp, 56(t1)",
        "csrr t5, satp",
        "sd t5, 64(t1)",
        // Resume only the first known User ecall. Other outcomes return
        // directly to the trusted witness so Rust can reject the evidence.
        "li t5, 8",
        "bne t2, t5, 4f",
        "andi t3, t3, 256",
        "bnez t3, 4f",
        "ld t2, 0(t0)",
        "li t5, 1",
        "bne t2, t5, 4f",
        "addi t4, t4, 4",
        "csrw sepc, t4",
        "csrrw sp, sscratch, sp",
        "sret",
        "4:",
        "lla t0, 5f",
        "csrw sepc, t0",
        "li t0, 256",
        "csrs sstatus, t0",
        "sret",
        "5:",
        "ld ra, 0(sp)",
        "ld gp, 8(sp)",
        "ld tp, 16(sp)",
        "ld t1, 32(sp)",
        "ld t2, 40(sp)",
        "csrw stvec, t2",
        "ld t2, 48(sp)",
        "csrw sepc, t2",
        "ld t2, 56(sp)",
        "csrw scause, t2",
        "ld t2, 64(sp)",
        "csrw stval, t2",
        "ld t2, 72(sp)",
        "csrw sscratch, t2",
        "ld t0, 24(sp)",
        "addi sp, sp, 96",
        "csrw sie, t1",
        "csrw sstatus, t0",
        "ret",
        ".option pop",
    )
}
