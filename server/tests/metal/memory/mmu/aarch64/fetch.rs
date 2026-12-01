//! Observe only the fixed witness's instruction abort with EL1 interrupts masked.
use core::arch::{asm, global_asm};
#[repr(C)]
#[derive(Default)]
struct Fault {
    esr: u64,
    pc: u64,
    far: u64,
}

// Only the synchronous current-EL SPx slot can return; unexpected slots
// terminate the scenario. x1 points at this invocation's local record.
unsafe extern "C" {
    fn n11_fetch_vectors();
}
global_asm!(
    ".text",
    ".p2align 11",
    ".global n11_fetch_vectors",
    "n11_fetch_vectors:",
    ".rept 4",
    "b 3f",
    ".balign 128",
    ".endr",
    "mrs x9, esr_el1",
    "mrs x10, elr_el1",
    "mrs x11, far_el1",
    "cmp x10, x0",
    "b.ne 3f",
    "cmp x11, x0",
    "b.ne 3f",
    "lsr x12, x9, #26",
    "cmp x12, #0x21",
    "b.ne 3f",
    "stp x9, x10, [x1]",
    "str x11, [x1, #16]",
    // Resume only the probe's fixed return, after its BLR.
    "msr elr_el1, x30",
    "eret",
    ".balign 128",
    ".rept 11",
    "b 3f",
    ".balign 128",
    ".endr",
    "3: b 3b"
);

pub(crate) unsafe fn expect_fetch_fault(address: u64, mapped: bool) {
    let mut fault = Fault::default();
    unsafe {
        asm!(
            "mrs x13, vbar_el1", "mrs x14, elr_el1", "mrs x15, spsr_el1",
            "mrs x16, esr_el1", "mrs x17, far_el1",
            "msr vbar_el1, {vector}", "isb", "blr x0",
            "msr vbar_el1, x13", "msr elr_el1, x14", "msr spsr_el1, x15",
            "msr esr_el1, x16", "msr far_el1, x17", "isb",
            vector=in(reg) n11_fetch_vectors as *const () as usize, inout("x0") address => _,
            in("x1") &mut fault, out("x9") _,out("x10") _,out("x11") _,out("x12") _,
            out("x13") _,out("x14") _,out("x15") _,out("x16") _,out("x17") _,out("x30") _,
        )
    };
    assert_eq!((fault.pc, fault.far), (address, address));
    assert_eq!(fault.esr >> 26, 0x21);
    assert_eq!(fault.esr & 0x3f, if mapped { 0xf } else { 7 });
}
