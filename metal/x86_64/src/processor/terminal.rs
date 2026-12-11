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
