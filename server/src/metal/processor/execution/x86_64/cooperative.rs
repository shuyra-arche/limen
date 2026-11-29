//! Win64 cooperative call boundary, shared by the native x86_64 profiles.

use core::{arch::naked_asm, mem::offset_of};

use super::{
    continuation::{Saved, launch},
    profile::{AVX_XCR0, Observation},
};

// Ordinary compiler-generated code uses the base ABI. AVX is admitted only
// for trusted asynchronous native spans with the complete xstate Frame.
#[cfg(target_feature = "avx")]
compile_error!("cooperative x86_64 requires the base x87/SSE execution profile");

pub(in crate::metal::processor::execution) fn ready() -> bool {
    Observation::read().is_some_and(|profile| profile.ready())
}

/// Save a normal call continuation (including the Win64 nonvolatile
/// integers and the complete base floating/SIMD environment). GS and the
/// interrupt configuration belong to the executing processor, not the Unit.
#[unsafe(naked)]
pub(super) unsafe extern "win64" fn switch(
    outgoing: *mut Saved,
    incoming: *const Saved,
    argument: *const (),
) {
    naked_asm!(
        "mov rax, [rsp]",
        "mov [rcx + {resume}], rax",
        "lea rax, [rsp + 8]",
        "mov [rcx + {stack}], rax",
        "mov [rcx + {preserved} + 0], rbx",
        "mov [rcx + {preserved} + 8], rbp",
        "mov [rcx + {preserved} + 16], rdi",
        "mov [rcx + {preserved} + 24], rsi",
        "mov [rcx + {preserved} + 32], r12",
        "mov [rcx + {preserved} + 40], r13",
        "mov [rcx + {preserved} + 48], r14",
        "mov [rcx + {preserved} + 56], r15",
        "fxsave64 [rcx + {floating}]",
        "mov r11, rdx",
        "mov rax, cr4",
        "bt rax, 18",
        "jnc 2f",
        "xor ecx, ecx",
        "xgetbv",
        "cmp eax, {avx_xcr0}",
        "jne 2f",
        // Under the base x64 call ABI every upper lane is volatile.
        "vzeroupper",
        "2: mov rdx, r11",
        "fxrstor64 [rdx + {floating}]",
        "mov rbx, [rdx + {preserved} + 0]",
        "mov rbp, [rdx + {preserved} + 8]",
        "mov rdi, [rdx + {preserved} + 16]",
        "mov rsi, [rdx + {preserved} + 24]",
        "mov r12, [rdx + {preserved} + 32]",
        "mov r13, [rdx + {preserved} + 40]",
        "mov r14, [rdx + {preserved} + 48]",
        "mov r15, [rdx + {preserved} + 56]",
        "mov rax, [rdx + {resume}]",
        "mov rsp, [rdx + {stack}]",
        "mov rcx, r8",
        "cld",
        "jmp rax",
        resume = const offset_of!(Saved, resume),
        stack = const offset_of!(Saved, stack),
        preserved = const offset_of!(Saved, preserved),
        floating = const offset_of!(Saved, floating),
        avx_xcr0 = const AVX_XCR0,
    )
}

/// Enter the resident dispatcher with this target's existing kernel ABI.
#[unsafe(naked)]
pub(super) unsafe extern "win64" fn start_stack(
    stack: usize,
    entry: extern "C" fn(*const ()) -> !,
    argument: *const (),
) -> ! {
    core::arch::naked_asm!("mov rsp, rcx", "sub rsp, 32", "mov rcx, r8", "call {launch}", "ud2", launch = sym launch);
}
