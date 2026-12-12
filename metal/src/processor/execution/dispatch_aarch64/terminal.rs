//! Connect the selected native entry to the original emergency material.

use crate::processor::entry::arm::{
    Vectors,
    terminal::{Observation, Terminal, TerminalSet},
};

use crate::processor::execution::terminal::trap;

unsafe extern "Rust" {
    pub(in crate::processor::execution) static LIMEN_ARM_TERMINAL: TerminalSet;
}

#[doc(hidden)]
pub const fn configure<T: Terminal>() -> TerminalSet {
    TerminalSet::new::<T>(&trap::TOP, report)
}

pub(crate) fn vectors() -> Vectors {
    // The Image initializes the terminal entry before any vector is installed.
    unsafe { LIMEN_ARM_TERMINAL.vectors() }
}

pub(in crate::processor::execution) fn park() -> ! {
    unsafe { LIMEN_ARM_TERMINAL.park() }
}

fn report(observation: Observation) -> ! {
    trap::Trap {
        cause: observation.slot,
        pc: observation.pc,
        value: observation.value,
        stack: observation.stack,
        status: observation.status,
    }
    .report()
}
