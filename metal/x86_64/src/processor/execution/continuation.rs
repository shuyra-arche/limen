//! Native entry and exact IRETQ restoration of the original frame.

use core::{arch::naked_asm, mem::offset_of};
use metal::processor::execution::x86_64::{AVX_XCR0, AVX_XSAVE_BYTES, Entry};

use super::cooperative;

pub(super) fn initial(stack: usize, entry: Entry) -> Saved {
    let mut saved = Saved {
        resume: (first as *const ()).addr(),
        stack,
        ..Saved::EMPTY
    };
    saved.preserved[4] = (entry as *const ()).addr();
    saved
}

pub(super) unsafe fn resume(frame: &Frame, outgoing: *mut Saved) {
    // Restore directly. No call frame is written below the interrupted RSP.
    let incoming = Saved {
        resume: (enter_frame as *const ()).addr(),
        stack: frame.rsp,
        ..Saved::EMPTY
    };
    unsafe { cooperative::switch(outgoing, &incoming, core::ptr::from_ref(frame).cast()) };
}

/// The first entry has an aligned unused stack. Supply Win64 home space
/// before a real call; the Rust stub invokes the target's actual C ABI.
#[unsafe(naked)]
unsafe extern "win64" fn first() -> ! {
    naked_asm!(
        "sub rsp, 32",
        "mov rdx, r12",
        "call {launch}",
        "ud2",
        launch = sym launch,
    )
}

pub(super) extern "win64" fn launch(
    argument: *const (),
    entry: extern "C" fn(*const ()) -> !,
) -> ! {
    entry(argument)
}

/// Both an IRQ return and a retained-frame resume enter with the exact
/// aligned image in RCX. IRETQ restores the original SS:RSP and flags.
#[unsafe(naked)]
pub(super) extern "win64" fn enter_frame(_frame: *const ()) -> ! {
    naked_asm!(
        "mov rsp, rcx",
        "cmp qword ptr [rsp + {wide}], 0",
        "je 2f",
        "mov eax, {avx_xcr0}",
        "xor edx, edx",
        "xrstor64 [rsp]",
        "jmp 3f",
        "2: fxrstor64 [rsp]",
        "3: add rsp, {xstate}",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdi",
        "pop rsi",
        "pop rbp",
        "pop rbx",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "iretq",
        xstate = const AVX_XSAVE_BYTES,
        wide = const offset_of!(Frame, wide),
        avx_xcr0 = const AVX_XCR0,
    );
}

use super::layout::{Frame, Saved};
