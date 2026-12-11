//! RV64 psABI, IRQ, User and extension operations supplied by the Backend.

use core::arch::asm;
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
