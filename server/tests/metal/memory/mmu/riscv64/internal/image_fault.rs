//! Check local ordinary RAM permissions in the guest's own supervisor exception window.
use core::arch::naked_asm;

#[derive(Debug, Default)]
#[repr(C)]
struct Fault {
    cause: usize,
    pc: usize,
    address: usize,
    store_pc: usize,
}

/// The only possible executable target is the fixture's fixed two-instruction
/// witness, which writes a0 and returns through ra. A successful fetch leaves
/// the caller's zero record intact. A fault records the native trap registers.
#[unsafe(naked)]
unsafe extern "C" fn probe(target: usize, result: &mut Fault, store: usize) {
    naked_asm!(
        ".option push",
        ".option norvc",
        "mv t2, a2",
        "csrrci a2, sstatus, 2",
        "csrr a3, stvec",
        "csrr a4, sepc",
        "csrr a5, scause",
        "csrr a6, stval",
        "mv a7, ra",
        "lla t0, 3f",
        "csrw stvec, t0",
        "bnez t2, 5f",
        "jalr ra, a0, 0",
        "j 4f",
        "5:",
        "lla t0, 6f",
        "sd t0, 24(a1)",
        "6:",
        "sd zero, 0(a0)",
        "j 4f",
        ".balign 4",
        "3:",
        "csrr t0, scause",
        "sd t0, 0(a1)",
        "csrr t0, sepc",
        "sd t0, 8(a1)",
        "csrr t0, stval",
        "sd t0, 16(a1)",
        "lla t0, 4f",
        "csrw sepc, t0",
        "sret",
        "4:",
        "mv ra, a7",
        "csrw stvec, a3",
        "csrw sepc, a4",
        "csrw scause, a5",
        "csrw stval, a6",
        "csrw sstatus, a2",
        "ret",
        ".option pop",
    )
}

/// The owning test keeps its stack and vector mapped and controls this hart
/// throughout the synchronous attempt. The projected address is page-aligned.
pub(crate) unsafe fn expect_fetch_fault(address: u64) {
    let mut fault = Fault::default();
    unsafe { probe(address as usize, &mut fault, 0) };
    assert_eq!(
        fault.cause, 12,
        "expected an instruction page fault: {fault:?}"
    );
    assert_eq!(fault.pc, address as usize);
    assert_eq!(fault.address, address as usize);
}

/// Attempt one aligned store to the fixture's admitted page. The original
/// hart controls its vector, stack and backing Cell through the whole probe.
pub(crate) unsafe fn expect_store_fault(address: u64) {
    let mut fault = Fault::default();
    unsafe { probe(address as usize, &mut fault, 1) };
    assert_eq!(fault.cause, 15, "expected a store page fault: {fault:?}");
    assert_ne!(fault.store_pc, 0);
    assert_eq!(fault.pc, fault.store_pc);
    assert_eq!(fault.address, address as usize);
}
