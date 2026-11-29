//! Permanent supervisor traps for the RISC-V integer execution profile.

use core::{
    arch::{asm, naked_asm},
    mem::offset_of,
    ops::Range,
};

use crate::metal::{
    interrupt::{
        riscv64::internal::supervisor::{self, Cause},
        treaty::TimerReceipt,
    },
    processor::{
        description::riscv64::status::{SUPERVISOR_PREVIOUS, Status},
        execution::continuation::Continuation,
        executor::{local, riscv64::entry as machine},
        treaty::entry::{EntryControl, RuntimeInstallation},
    },
};

use super::{
    continuation::{Frame, enter_frame},
    profile,
    terminal::trap as terminal,
};
use crate::metal::processor::execution::runtime::{
    Capture, Entry, InstallError, Interrupt, Return, RuntimeTrap,
};

const STACK_BYTES: usize = 16 * 1024;
const INTERRUPT: usize = 1 << (usize::BITS - 1);
const SOFTWARE_CAUSE: usize = INTERRUPT | 1;
const TIMER_CAUSE: usize = INTERRUPT | 5;

/// The actual supervisor sources admitted by the installed receiver.
#[derive(Clone, Copy)]
pub enum Sources {
    Software,
    Timer,
    Both,
}

impl Sources {
    const fn software(self) -> bool {
        matches!(self, Self::Software | Self::Both)
    }

    const fn timer(self) -> bool {
        matches!(self, Self::Timer | Self::Both)
    }
}

/// Permanent supervisor trap stack and its original configured sources.
pub(in crate::metal::processor::execution) struct Material {
    stack: crate::metal::processor::treaty::Stack<STACK_BYTES>,
    sources: Sources,
}

impl RuntimeTrap {
    pub const fn new(entry: Entry, sources: Sources) -> Self {
        Self::from_material(
            Material {
                stack: crate::metal::processor::treaty::Stack::new(),
                sources,
            },
            entry,
        )
    }

    pub(in crate::metal::processor) fn ordinary_context(&self) -> bool {
        !self.stack().contains(&local::stack_pointer())
    }

    pub(in crate::metal::processor) fn covers_enabled(&self) -> bool {
        supervisor::enabled_covered(
            self.material.sources.software(),
            self.material.sources.timer(),
        )
    }

    pub(in crate::metal::processor) fn stop_ready(&self) -> bool {
        self.material.sources.timer() && supervisor::enabled_covered(false, true)
    }

    pub(in crate::metal::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed.vector == self.ordinary_entry().vector && observed.scratch == 0
    }

    pub(in crate::metal::processor) fn stack(&self) -> Range<usize> {
        self.material.stack.range()
    }
}

// The original terminal vector remains independent of sscratch.
// The integer save shape and actual supervisor line masks must hold.
unsafe impl RuntimeInstallation for RuntimeTrap {
    type Controls = machine::Entry;

    fn qualified(&self) -> bool {
        profile::integer(machine::status()) && supervisor::all_masked()
    }

    fn required(&self) -> Self::Controls {
        machine::Entry {
            vector: vector as *const () as usize,
            scratch: self.material.stack.top(),
        }
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        let entry = self.required();
        // The old vector uses its independent terminal stack without consulting
        // sscratch. After stvec changes, the new vector has its full stack.
        unsafe {
            asm!(
                "csrw sscratch, {stack}",
                "csrw stvec, {vector}",
                stack = in(reg) entry.scratch,
                vector = in(reg) entry.vector,
                options(nostack),
            );
        }
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        machine::Native::observe()
    }
}

/// The original live supervisor frame, cause and local return position.
pub(in crate::metal::processor::execution) struct Native<'frame> {
    cause: Cause,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

impl Interrupt<'_> {
    /// Observe the original supervisor cause; this grants no reception right.
    pub fn cause(&self) -> Cause {
        self._native.cause
    }
}

/// Consume the accepted capture to request one native return redirection.
/// The original occupancy and stop permission are checked by Execution.
pub(in crate::metal::processor) fn request_return(
    receipt: TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Continuation,
    retain: Option<&'static Continuation>,
) -> bool {
    let interrupt = receipt.into_interrupt();
    if interrupt.cause() != Cause::Timer
        || !span.contains(&interrupt._native.frame.pc)
        || interrupt._native.returning.is_some()
    {
        return false;
    }
    *interrupt._native.returning = Some(Return::new(dispatcher, retain));
    true
}

extern "C" fn dispatch(frame: &mut Frame, cause: usize) -> bool {
    let status = Status::from_bits(frame.status);
    if !status.previous_supervisor() || !profile::integer(status) {
        return false;
    }
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    let mut returning = None;
    let cause = match cause {
        SOFTWARE_CAUSE if runtime.material.sources.software() => Cause::Software,
        TIMER_CAUSE if runtime.material.sources.timer() => Cause::Timer,
        _ => return false,
    };
    let native = Native {
        cause,
        frame,
        returning: &mut returning,
    };
    runtime.handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(returning) = returning {
        unsafe { returning.complete(processor, frame) };
    }
    true
}

#[unsafe(naked)]
#[rustc_align(4)]
unsafe extern "C" fn vector() -> ! {
    naked_asm!(
        // Before stores can occur, sp names either the admitted mapped stack or
        // zero. The short swap/store prefix uses no recoverable instructions.
        "csrrw sp, sscratch, sp",
        "beqz sp, 4f",
        "addi sp, sp, -{size}",
        "sd t0, 5*8(sp)",
        "csrrw t0, sscratch, zero",
        "sd t0, 2*8(sp)",
        "sd zero, 0(sp)",
        // The status and PC are saved before dispatch. An unsupported trap
        // uses the independent terminal path and never returns through here.
        "sd x1, 1*8(sp)",
        "sd x3, 3*8(sp)",
        "sd x4, 4*8(sp)",
        "sd x6, 6*8(sp)",
        "sd x7, 7*8(sp)",
        "sd x8, 8*8(sp)",
        "sd x9, 9*8(sp)",
        "sd x10, 10*8(sp)",
        "sd x11, 11*8(sp)",
        "sd x12, 12*8(sp)",
        "sd x13, 13*8(sp)",
        "sd x14, 14*8(sp)",
        "sd x15, 15*8(sp)",
        "sd x16, 16*8(sp)",
        "sd x17, 17*8(sp)",
        "sd x18, 18*8(sp)",
        "sd x19, 19*8(sp)",
        "sd x20, 20*8(sp)",
        "sd x21, 21*8(sp)",
        "sd x22, 22*8(sp)",
        "sd x23, 23*8(sp)",
        "sd x24, 24*8(sp)",
        "sd x25, 25*8(sp)",
        "sd x26, 26*8(sp)",
        "sd x27, 27*8(sp)",
        "sd x28, 28*8(sp)",
        "sd x29, 29*8(sp)",
        "sd x30, 30*8(sp)",
        "sd x31, 31*8(sp)",
        "csrr t0, sstatus",
        "sd t0, {status}(sp)",
        "andi t0, t0, {supervisor}",
        "beqz t0, 3f",
        "csrr t0, sepc",
        "sd t0, {pc}(sp)",
        "csrr a1, scause",
        "bgez a1, 3f",
        "mv a0, sp",
        "call {dispatch}",
        "beqz a0, 3f",
        "addi t0, sp, {size}",
        "csrw sscratch, t0",
        "mv a0, sp",
        "tail {enter_frame}",
        "3: ld sp, 2*8(sp)",
        "tail {terminal}",
        "4: csrrw sp, sscratch, zero",
        "tail {terminal}",
        size = const size_of::<Frame>(),
        status = const offset_of!(Frame, status),
        pc = const offset_of!(Frame, pc),
        supervisor = const SUPERVISOR_PREVIOUS,
        dispatch = sym dispatch,
        enter_frame = sym enter_frame,
        terminal = sym terminal,
    );
}
