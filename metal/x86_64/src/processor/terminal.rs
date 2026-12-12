//! Long-mode exceptions on the original emergency stack.

use core::arch::{asm, naked_asm};
use metal::processor::entry::x86_64::{
    Descriptor, IDT_ENTRIES, Observation, Terminal, TerminalSet, Vector,
};

unsafe extern "Rust" {
    pub(super) static LIMEN_X86_TERMINAL: TerminalSet;
}

pub struct LongModeTerminal;

unsafe impl Terminal for LongModeTerminal {
    const USER_SEGMENTS: [u64; 2] = [0x00af_fb00_0000_ffff, 0x00cf_f300_0000_ffff];
    fn gate(address: usize, selector: u16, ist: u8) -> [u8; 16] {
        super::descriptor::gate(address, selector, ist)
    }
    fn task_state(stacks: [u64; 7]) -> [u8; 104] {
        super::descriptor::task_state(stacks)
    }
    fn task_descriptor(base: usize, busy: bool) -> [u64; 2] {
        let [low, high] = super::descriptor::task_descriptor(base);
        [low | (u64::from(busy) << 41), high]
    }
    fn long_kernel_code(descriptor: u64) -> bool {
        super::descriptor::long_kernel_code(descriptor)
    }

    const VECTORS: Vector = vectors;

    unsafe fn load_idt(idtr: Descriptor) {
        unsafe { asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags)) };
    }

    fn park() -> ! {
        park()
    }
}

#[unsafe(naked)]
unsafe extern "sysv64" fn vectors() -> ! {
    naked_asm!(
        ".set vector, 0",
        ".rept {count}",
        "2:",
        ".if vector != 8 && vector != 10 && vector != 11 && vector != 12 && vector != 13 && vector != 14 && vector != 17 && vector != 21 && vector != 29 && vector != 30",
        "push 0",
        ".endif",
        "push vector",
        "jmp 3f",
        ".fill {stride} - (. - 2b), 1, 0x90",
        ".set vector, vector + 1",
        ".endr",
        "3: cli",
        "cld",
        "xor eax, eax",
        "mov rcx, [rip + {config} + {top}]",
        "xchg [rcx], rax",
        "test rax, rax",
        "jz 4f",
        "mov rdi, rsp",
        "mov rsp, rax",
        "call {capture}",
        "4: hlt",
        "jmp 4b",
        stride = const TerminalSet::VECTOR_BYTES,
        count = const IDT_ENTRIES,
        config = sym LIMEN_X86_TERMINAL,
        top = const TerminalSet::STACK_TOP,
        capture = sym capture,
    );
}

/// All runtime terminal gates have a trusted IST and an IDT tail installed
/// before LIDT. Do not consult this tail from the original firmware IDT.
#[unsafe(naked)]
pub(super) unsafe extern "sysv64" fn runtime_vectors() -> ! {
    naked_asm!(
        ".set vector, 0",
        ".rept {count}",
        "2:",
        ".if vector != 8 && vector != 10 && vector != 11 && vector != 12 && vector != 13 && vector != 14 && vector != 17 && vector != 21 && vector != 29 && vector != 30",
        "push 0",
        ".endif",
        "push vector",
        "jmp 3f",
        ".fill {stride} - (. - 2b), 1, 0x90",
        ".set vector, vector + 1",
        ".endr",
        "3: cli",
        "cld",
        "mov rdi,rsp",
        "sub rsp,16",
        "sidt [rsp]",
        "mov rcx,[rsp+2]",
        "mov rcx,[rcx+{tail}]",
        "mov edx,1",
        "mov rax,[rcx]",
        "cmp rax,1",
        "jbe 4f",
        "lock cmpxchg [rcx],rdx",
        "je 6f",
        "4: lea rcx,[rip+{secondary}]",
        "mov rax,[rcx]",
        "test rax,rax",
        "jz 5f",
        "cmp rax,1",
        "je 7f",
        "lock cmpxchg [rcx],rdx",
        "jne 7f",
        "jmp 6f",
        "5: mov rcx,[rip+{config}+{top}]",
        "xchg [rcx],rax",
        "test rax,rax",
        "jz 7f",
        "6: mov rsp,rax",
        "call {capture}",
        "7: hlt",
        "jmp 7b",
        stride = const TerminalSet::VECTOR_BYTES,
        count = const IDT_ENTRIES,
        tail = const IDT_ENTRIES * size_of::<metal::processor::entry::x86_64::Gate>(),
        secondary=sym metal::processor::treaty::SECONDARY,
        config = sym LIMEN_X86_TERMINAL,
        top = const TerminalSet::STACK_TOP,
        capture = sym capture,
    );
}

pub(super) fn runtime_vector(vector: u8) -> usize {
    runtime_vectors as *const () as usize + usize::from(vector) * TerminalSet::VECTOR_BYTES
}

// The vector stubs normalize the error-code slot. Hardware supplies the rest
// of the 64-bit frame, including the interrupted RSP even for a same-ring trap.
#[repr(C)]
struct Frame {
    vector: usize,
    error: usize,
    rip: usize,
    cs: usize,
    flags: usize,
    rsp: usize,
    ss: usize,
}

unsafe extern "sysv64" fn capture(frame: *const Frame) -> ! {
    let Frame {
        vector,
        error,
        rip,
        rsp,
        ..
    } = unsafe { frame.read() };
    let mut value = 0;
    if vector == 14 {
        unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    }
    unsafe {
        LIMEN_X86_TERMINAL.report(Observation {
            cause: vector,
            pc: rip,
            value,
            stack: rsp,
            status: error,
        })
    }
}

#[unsafe(naked)]
extern "sysv64" fn park() -> ! {
    naked_asm!("cli", "2: hlt", "jmp 2b");
}
