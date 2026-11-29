//! Original same-level IRQ capture and exact IRETQ return.

use core::{arch::naked_asm, mem::size_of, ops::Range};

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

use super::super::continuation::{FXSAVE_BYTES, Frame, enter_frame};

static INITIAL_MXCSR: u32 = 0x1f80;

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
    *irq._native.returning = Some(Return::new(dispatcher, retain));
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
        "sub rsp, {fxsave}",
        // FXSAVE does not initialize every reserved byte. Initialize the
        // complete memory image before it is borrowed as a Rust Frame.
        "cld",
        "mov rdi, rsp",
        "xor eax, eax",
        "mov ecx, {words}",
        "rep stosq",
        "fxsave64 [rsp]",
        "fninit",
        "ldmxcsr [rip + {initial_mxcsr}]",
        "cld",
        "mov rdi, rsp",
        "call {dispatch}",
        "mov rcx, rsp",
        "jmp {enter_frame}",
        fxsave = const FXSAVE_BYTES,
        words = const FXSAVE_BYTES / size_of::<usize>(),
        initial_mxcsr = sym INITIAL_MXCSR,
        dispatch = sym dispatch,
        enter_frame = sym enter_frame,
    );
}
