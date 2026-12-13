//! The original IRQ save sequence before the Image dispatch.

use core::{arch::naked_asm, mem::offset_of};
use metal::processor::execution::x86_64::{AVX_XCR0, AVX_XSAVE_BYTES, ExecutionSet};

use super::{LIMEN_X86_EXECUTION, continuation::enter_frame};

static INITIAL_MXCSR: u32 = 0x1f80;

#[repr(align(64))]
struct InitialState {
    _bytes: [u8; AVX_XSAVE_BYTES],
}

static INITIAL_XSTATE: InitialState = InitialState {
    _bytes: {
        let mut bytes = [0; AVX_XSAVE_BYTES];
        bytes[24] = 0x80;
        bytes[25] = 0x1f;
        bytes
    },
};

#[unsafe(naked)]
pub(super) unsafe extern "sysv64" fn vector() -> ! {
    naked_asm!(
        // The interrupt gate clears IF. IST provides the IRQ stack and
        // hardware supplies the five-word frame including original SS:RSP.
        "push rax",
        "push rcx",
        "push rdx",
        "push rbx",
        "push rbp",
        "push rsi",
        "push rdi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov rsi, rsp",
        "sub rsp, {frame_size}",
        "and rsp, -64",
        // The hardware IRQ stack has 16-byte alignment. Copy its already
        // saved integer image into the complete 64-byte-aligned Frame.
        "cld",
        "lea rdi, [rsp + {registers}]",
        "mov ecx, 20",
        "rep movsq",
        // Neither native save instruction initializes reserved bytes.
        "mov rdi, rsp",
        "xor eax, eax",
        "mov ecx, {words}",
        "rep stosq",
        "mov qword ptr [rsp + {wide}], 0",
        // The original admission proved the enabled state before this
        // vector could run. Ordinary code may not change its control.
        "mov rax, cr4",
        "bt rax, 18",
        "jnc 2f",
        "xor ecx, ecx",
        "xgetbv",
        "test edx, edx",
        "jne 5f",
        "cmp eax, {avx_xcr0}",
        "je 3f",
        "cmp eax, 3",
        "jne 5f",
        "2:",
        "fxsave64 [rsp]",
        "fninit",
        "ldmxcsr [rip + {initial_mxcsr}]",
        "jmp 4f",
        "3:",
        "xsave64 [rsp]",
        "xrstor64 [rip + {initial_xstate}]",
        "mov qword ptr [rsp + {wide}], 1",
        "4:",
        "cld",
        "mov rdi, rsp",
        "call [rip + {execution} + {dispatch}]",
        "mov rcx, rsp",
        "jmp {enter_frame}",
        "5: ud2",
        frame_size = const size_of::<Frame>(),
        words = const AVX_XSAVE_BYTES / size_of::<usize>(),
        registers = const offset_of!(Frame, registers),
        wide = const offset_of!(Frame, wide),
        avx_xcr0 = const AVX_XCR0,
        initial_xstate = sym INITIAL_XSTATE,
        initial_mxcsr = sym INITIAL_MXCSR,
        execution = sym LIMEN_X86_EXECUTION,
        dispatch = const ExecutionSet::DISPATCH,
        enter_frame = sym enter_frame,
    );
}

use super::layout::Frame;
