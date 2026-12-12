//! RV64 psABI, IRQ, User and extension operations supplied by the Backend.

use core::arch::asm;
use metal::processor::{
    description::riscv64::status::Status,
    execution::riscv64::{EXTENSION_MASK, INTERRUPTS_PREVIOUS, SIE},
};
use metal::processor::{
    entry::riscv64::{Entry as EntryRegisters, Vector},
    execution::riscv64::{
        EnterUser, Execution, ExecutionSet, Frame, RunWindow, Saved, StartStack, Switch,
        extension::Registers,
    },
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

mod continuation;
mod cooperative;
mod floating;
mod irq;
mod segment;
mod user;
mod vector;

pub struct SupervisorExecution;

unsafe impl Execution for SupervisorExecution {
    fn integer(status: metal::processor::description::riscv64::status::Status) -> bool {
        crate::execution_profile::integer(status)
    }
    fn valid_frame(frame: &Frame, span: &core::ops::Range<usize>) -> bool {
        let status = Status::from_bits(frame.status);
        span.contains(&frame.pc)
            && status.previous_supervisor()
            && status.masked()
            && status.extensions_off()
    }
    /// Project an already authorized ordinary dispatcher onto this frame.
    ///
    /// # Safety
    /// The caller owns the frame and saved dispatcher. The old state is
    /// already retained or its abandonment has independently been authorized.
    unsafe fn project_dispatcher(frame: &mut Frame, saved: &Saved) {
        let global = frame.registers[3];
        let local = frame.registers[4];
        frame.registers = [0; 32];
        frame.registers[1] = saved.resume;
        frame.registers[2] = saved.stack;
        frame.registers[3] = global;
        frame.registers[4] = local;
        frame.registers[8..10].copy_from_slice(&saved.preserved[..2]);
        frame.registers[18..28].copy_from_slice(&saved.preserved[2..]);
        frame.pc = saved.resume;
        frame.status &= !(SIE | INTERRUPTS_PREVIOUS | EXTENSION_MASK);
        frame.extension = 0;
    }

    const VECTOR: Vector = irq::vector;
    const SWITCH: Switch = cooperative::switch;
    const START_STACK: StartStack = cooperative::start_stack;
    const ENTER_USER: EnterUser = user::enter;
    const RUN_WINDOW: RunWindow = segment::enter;
    const FLOAT_SINGLE: Registers = floating::SINGLE;
    const FLOAT_DOUBLE: Registers = floating::DOUBLE;
    const VECTOR_REGISTERS: Registers = vector::REGISTERS;

    unsafe fn resume(frame: &Frame, outgoing: *mut Saved) {
        let incoming = Saved::from_entry(frame.registers[2], continuation::enter_frame);
        unsafe { cooperative::switch(outgoing, &incoming, core::ptr::from_ref(frame).cast()) };
    }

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

    unsafe fn vector_length() -> usize {
        unsafe { vector::vlenb() }
    }
}
