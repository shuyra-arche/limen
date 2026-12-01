//! Check supervisor instruction-fetch #PF on the fixture's own fixed witness.
use core::arch::{asm, naked_asm};

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Idtr {
    limit: u16,
    base: usize,
}
#[repr(C)]
#[derive(Default)]
struct Fault {
    error: usize,
    pc: usize,
    address: usize,
}

// Hardware pushed error, RIP, CS, RFLAGS, RSP and SS. The call's return
// address is still on the interrupted stack. Resume only a matching fetch
// of the expected fixture address at the probe's fixed return site.
#[unsafe(naked)]
unsafe extern "C" fn page_fault() -> ! {
    naked_asm!(
        "mov rax,[rsp]",
        "test rax,16",
        "jz 3f",
        "mov rcx,cr2",
        "cmp rcx,r10",
        "jne 3f",
        "cmp [rsp+8],r10",
        "jne 3f",
        "mov [r11],rax",
        "mov [r11+8],r10",
        "mov [r11+16],rcx",
        "lea rax,[rip+n11_fetch_return]",
        "mov [rsp+8],rax",
        "add rsp,8",
        "iretq",
        "3: jmp 3b"
    );
}

pub(crate) unsafe fn expect_fetch_fault(address: u64, mapped: bool) {
    let mut original = Idtr { limit: 0, base: 0 };
    unsafe { asm!("sidt [{}]",in(reg) &mut original, options(nostack,preserves_flags)) };
    assert_eq!(original.limit as usize + 1, 4096);
    let mut gates = [0u128; 256];
    unsafe {
        core::ptr::copy_nonoverlapping(original.base as *const u8, gates.as_mut_ptr().cast(), 4096)
    };
    let offset = page_fault as *const () as usize as u128;
    // Preserve the original selector, IST and gate attributes.
    let offsets = 0xffff | (0xffff_u128 << 48) | (0xffff_ffff_u128 << 64);
    gates[14] = (gates[14] & !offsets)
        | (offset & 0xffff)
        | ((offset >> 16 & 0xffff) << 48)
        | ((offset >> 32) << 64);
    let idtr = Idtr {
        limit: original.limit,
        base: gates.as_ptr().addr(),
    };
    let mut fault = Fault::default();
    unsafe { probe(address as usize, &mut fault, &idtr, &original) };
    assert_eq!(
        (fault.pc, fault.address),
        (address as usize, address as usize)
    );
    assert_eq!(fault.error, 16 + usize::from(mapped));
}

#[unsafe(naked)]
unsafe extern "sysv64" fn probe(
    _target: usize,
    _fault: &mut Fault,
    _temporary: &Idtr,
    _original: &Idtr,
) {
    naked_asm!(
        "mov r10,rdi",
        "mov r11,rsi",
        "mov r8,rcx",
        "lidt [rdx]",
        "call r10",
        "jmp 2f",
        ".global n11_fetch_return",
        "n11_fetch_return:",
        "add rsp,8",
        "2: lidt [r8]",
        "ret"
    );
}
