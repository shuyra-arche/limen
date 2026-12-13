//! RV64 psABI, IRQ, User and extension operations supplied by the Backend.

mod layout;
mod profile;
use core::arch::asm;
pub use layout::{Frame, Saved};
use metal::processor::execution::{NativeFrame, NativeSwitch};
use metal::processor::{
    description::riscv64::status::Status,
    execution::riscv64::{EXTENSION_MASK, INTERRUPTS_PREVIOUS, SIE},
};
use metal::processor::{
    entry::riscv64::{Entry as EntryRegisters, Vector},
    execution::riscv64::{EnterUser, Entry, Execution, ExecutionSet},
};

unsafe extern "Rust" {
    static LIMEN_RISCV_EXECUTION: ExecutionSet;
}

// Called only after the native prefix has restored trusted gp, tp and sp.
macro_rules! call_selected {
    ($field:literal) => {
        concat!(
            ".option push\n.option norelax\n",
            "lla t0, {execution}\n.option pop\n",
            "ld t0, {",
            $field,
            "}(t0)\njalr t0"
        )
    };
}

pub mod component;
mod continuation;
mod cooperative;
mod floating;
mod irq;
mod segment;
mod user;
mod vector;

pub struct SupervisorExecution;

unsafe impl Execution for SupervisorExecution {
    fn page_fault(cause: usize) -> Option<metal::processor::treaty::PageFaultCause> {
        use metal::processor::treaty::PageFaultCause;
        match cause {
            12 => Some(PageFaultCause::Instruction),
            13 => Some(PageFaultCause::Load),
            15 => Some(PageFaultCause::Store),
            _ => None,
        }
    }

    fn integer(status: metal::processor::description::riscv64::status::Status) -> bool {
        profile::integer(status)
    }
    type Capture = Frame;
    type User = Frame;

    const VECTOR: Vector = irq::vector;
    const ENTER_USER: EnterUser = user::enter;

    unsafe fn install(entry: EntryRegisters) {
        // The old terminal vector ignores sscratch. The new vector has its
        // complete IRQ stack as soon as stvec changes.
        unsafe {
            asm!(
                "csrw sscratch, {stack}", "csrw stvec, {vector}",
                stack = in(reg) entry.scratch, vector = in(reg) entry.vector,
                options(nostack),
            )
        };
    }

    unsafe fn fault() -> (usize, u64) {
        let (address, satp);
        unsafe {
            asm!(
                "csrr {}, stval", "csrr {}, satp",
                out(reg) address, out(reg) satp, options(nomem, nostack)
            )
        };
        (address, satp)
    }

    unsafe fn trap_value() -> usize {
        let address;
        unsafe { asm!("csrr {}, stval", out(reg) address, options(nomem, nostack)) };
        address
    }
}

unsafe impl NativeSwitch for Saved {
    const PAIRED_CONTEXT: bool = true;
    const FUNDED_PEER: bool = true;
    fn initial(stack: usize, entry: Entry) -> Self {
        Self::from_entry(stack, entry)
    }
    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ()) {
        unsafe { cooperative::switch(outgoing, incoming, argument) }
    }
    unsafe fn start_stack(stack: usize, entry: Entry, argument: *const ()) -> ! {
        unsafe { cooperative::start_stack(stack, entry, argument) }
    }
}
unsafe impl NativeFrame for Frame {
    type Saved = Saved;
    const PAGE_FAULT: bool = true;
    fn admitted(&self) -> bool {
        let status = Status::from_bits(self.status);
        status.previous_supervisor() && profile::integer(status)
    }
    fn instruction(&self) -> usize {
        self.pc
    }
    fn valid_for(&self, span: &core::ops::Range<usize>) -> bool {
        let status = Status::from_bits(self.status);
        span.contains(&self.pc)
            && status.previous_supervisor()
            && status.masked()
            && status.extensions_off()
    }
    /// Project an already authorized ordinary dispatcher onto this frame.
    ///
    /// # Safety
    /// The caller owns the frame and saved dispatcher. The old state is
    /// already retained or its abandonment has independently been authorized.
    unsafe fn return_to(&mut self, saved: &Saved) {
        let global = self.registers[3];
        let local = self.registers[4];
        self.registers = [0; 32];
        self.registers[1] = saved.resume;
        self.registers[2] = saved.stack;
        self.registers[3] = global;
        self.registers[4] = local;
        self.registers[8..10].copy_from_slice(&saved.preserved[..2]);
        self.registers[18..28].copy_from_slice(&saved.preserved[2..]);
        self.pc = saved.resume;
        self.status &= !(SIE | INTERRUPTS_PREVIOUS | EXTENSION_MASK);
        self.extension = 0;
    }
    unsafe fn resume(&self, outgoing: *mut Saved) {
        let incoming = Saved::from_entry(self.registers[2], continuation::enter_frame);
        unsafe { cooperative::switch(outgoing, &incoming, core::ptr::from_ref(self).cast()) };
    }
}
