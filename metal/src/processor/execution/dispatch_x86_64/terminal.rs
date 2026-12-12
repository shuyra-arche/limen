//! Bind the original Metal IDT and emergency stack to the Image's native terminal.

use crate::processor::entry::x86_64::{Observation, Terminal, TerminalSet};
use crate::processor::{
    entry::x86_64::{Descriptor, Gate, IDT_ENTRIES},
    execution::terminal::trap as diagnostic,
    executor::x86_64::entry::current_code,
};

unsafe extern "Rust" {
    static LIMEN_X86_TERMINAL: TerminalSet;
}

#[doc(hidden)]
pub const fn configure<T: Terminal>() -> TerminalSet {
    TerminalSet::new::<T>(&diagnostic::TOP, report)
}

pub(super) fn operations() -> &'static TerminalSet {
    unsafe { &LIMEN_X86_TERMINAL }
}

pub(crate) fn idt() -> Descriptor {
    Descriptor {
        limit: (size_of::<[Gate; IDT_ENTRIES]>() - 1) as u16,
        base: (&raw const IDT).addr(),
    }
}

pub(crate) fn load_idt() {
    unsafe { install_idt(idt()) };
}

/// # Safety
/// The admitted processor owns the initialized table and original stacks.
pub(super) unsafe fn install_idt(descriptor: Descriptor) {
    unsafe { (operations().load_idt)(descriptor) };
}

static mut IDT: core::mem::MaybeUninit<[Gate; IDT_ENTRIES]> = core::mem::MaybeUninit::uninit();

/// Initialize the terminal gates once, on the major CPU before any launch.
///
/// # Safety
/// No CPU may use the diagnostic IDT until its initialization completes.
/// The current code selector and gates must remain usable by all entries.
pub(crate) unsafe fn initialize() {
    let selector = current_code();
    let slots = (&raw mut IDT).cast::<Gate>();
    for index in 0..IDT_ENTRIES {
        let addr = vector_address(index as u8);
        let gate = (operations().gate)(addr, selector, 0);
        unsafe { slots.add(index).write(gate) };
    }
    load_idt();
}

pub(in crate::processor) fn vector_address(vector: u8) -> usize {
    operations().vector_address(vector)
}

fn report(observation: Observation) -> ! {
    diagnostic::Trap {
        cause: observation.cause,
        pc: observation.pc,
        value: observation.value,
        stack: observation.stack,
        status: observation.status,
    }
    .report()
}

pub(in crate::processor::execution) fn park() -> ! {
    (operations().park)()
}
