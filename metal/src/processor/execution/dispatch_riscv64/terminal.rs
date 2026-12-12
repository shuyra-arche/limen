//! Connect native fatal entry to Server's original emergency stack and report.

use crate::processor::entry::riscv64::{Entry, Observation, Terminal, TerminalSet};

use crate::processor::execution::terminal::trap;

unsafe extern "Rust" {
    static LIMEN_RISCV_TERMINAL: TerminalSet;
}

#[doc(hidden)]
pub const fn configure<T: Terminal>() -> TerminalSet {
    TerminalSet::new::<T>(&trap::TOP, report)
}

pub(crate) fn entry() -> Entry {
    unsafe { LIMEN_RISCV_TERMINAL.entry() }
}

pub(in crate::processor::execution) fn park() -> ! {
    unsafe { LIMEN_RISCV_TERMINAL.park() }
}

fn report(observation: Observation, panic_sp: Option<usize>) -> ! {
    let trap = trap::Trap {
        cause: observation.cause,
        pc: observation.pc,
        value: observation.value,
        stack: observation.stack,
        status: observation.status,
    };
    match panic_sp {
        Some(sp) => trap.report_local(sp),
        None => trap.report(),
    }
}
