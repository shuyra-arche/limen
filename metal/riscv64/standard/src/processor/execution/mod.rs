//! RV64 psABI, IRQ, User and extension operations supplied by the Backend.

mod layout;
mod profile;
use core::arch::asm;
pub use layout::{Frame, Saved};
use metal::processor::description::riscv64::status::Status;
use metal::processor::{
    entry::riscv64::{Entry as EntryRegisters, Vector},
    execution::riscv64::{EnterUser, Execution, ExecutionSet},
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

    fn integer(status: Status) -> bool {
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
