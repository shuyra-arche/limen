//! Original same-level IRQ capture and exact IRETQ return.

use core::{
    arch::naked_asm,
    mem::{offset_of, size_of},
    ops::Range,
};

use crate::metal::{
    interrupt::treaty::TimerReceipt,
    processor::{
        description::x86_64::status,
        execution::{
            continuation::Continuation,
            runtime::{Capture, Interrupt, Return, RuntimeTrap},
            terminal::Terminal,
        },
        executor::local,
        treaty::execution::NativeFrame,
    },
};

use super::super::{
    continuation::{Frame, enter_frame},
    profile::{AVX_XCR0, AVX_XSAVE_BYTES},
};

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

/// The live original frame and installed vector relation.
pub(in crate::metal::processor::execution) struct Native<'frame> {
    runtime: &'static RuntimeTrap,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

impl Interrupt<'_> {
    pub fn vector(&self) -> u8 {
        self._native.runtime.material.vector
    }

    pub(in crate::metal) fn is_current(&self) -> bool {
        local::interrupt_local().is_some_and(|(processor, runtime)| {
            processor == self.processor() && core::ptr::eq(runtime, self._native.runtime)
        })
    }
}

/// Request a single return after the original timer receiver accepted the
/// live vector. Only the common execution owner can supply the continuation.
pub(in crate::metal::processor) fn request_return(
    receipt: TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    let irq = receipt.into_interrupt();
    if !irq.is_current() || !irq._native.frame.valid_for(span) || irq._native.returning.is_some() {
        return false;
    }
    *irq._native.returning = Some(Return::new(dispatcher, retain, span.clone()));
    true
}

extern "sysv64" fn dispatch(frame: &mut Frame) {
    let Some((processor, runtime)) = local::interrupt_local() else {
        Terminal::early().reject(format_args!("FAIL Limen IRQ on an unadmitted entry\n"));
    };
    let flags = status::Flags::from_bits(frame.flags);
    if !status::CodeSelector::from_bits(frame.cs as u16).ring_zero()
        || flags.nested_task()
        || flags.virtual_8086()
    {
        Terminal::early().reject(format_args!("FAIL Limen IRQ cannot return to this frame\n"));
    }
    let mut returning = None;
    let native = Native {
        runtime,
        frame,
        returning: &mut returning,
    };
    runtime.handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(returning) = returning {
        unsafe { returning.complete(processor, frame) };
    }
}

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
        "call {dispatch}",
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
        dispatch = sym dispatch,
        enter_frame = sym enter_frame,
    );
}
