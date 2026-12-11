//! Bind the original Server IDT and emergency stack to the Image's native terminal.

use crate::metal::processor::{
    description::x86_64::descriptor::{Descriptor, Gate, IDT_ENTRIES},
    execution::terminal::trap as diagnostic,
    executor::x86_64::entry::current_code,
};
use metal::processor::entry::x86_64::{Observation, Terminal, TerminalSet};

unsafe extern "Rust" {
    static LIMEN_X86_TERMINAL: TerminalSet;
}

#[doc(hidden)]
pub const fn configure<T: Terminal>() -> TerminalSet {
    TerminalSet::new::<T>(&diagnostic::TOP, report)
}

fn terminal() -> &'static TerminalSet {
    unsafe { &LIMEN_X86_TERMINAL }
}

pub(in crate::metal) fn idt() -> Descriptor {
    Descriptor {
        limit: (size_of::<[Gate; IDT_ENTRIES]>() - 1) as u16,
        base: (&raw const IDT).addr(),
    }
}

pub(in crate::metal) fn load_idt() {
    unsafe { install_idt(idt()) };
}

/// # Safety
/// The admitted processor owns the initialized table and original stacks.
pub(super) unsafe fn install_idt(descriptor: Descriptor) {
    unsafe { (terminal().load_idt)(descriptor) };
}

static mut IDT: core::mem::MaybeUninit<[Gate; IDT_ENTRIES]> = core::mem::MaybeUninit::uninit();

/// Initialize the terminal gates once, on the major CPU before any launch.
///
/// # Safety
/// No CPU may use the diagnostic IDT until its initialization completes.
/// The current code selector and gates must remain usable by all entries.
pub(in crate::metal) unsafe fn initialize() {
    let selector = current_code();
    let slots = (&raw mut IDT).cast::<Gate>();
    for index in 0..IDT_ENTRIES {
        let addr = vector_address(index as u8);
        let gate = Gate::interrupt(addr, selector, 0);
        unsafe { slots.add(index).write(gate) };
    }
    load_idt();
}

pub(in crate::metal::processor) fn vector_address(vector: u8) -> usize {
    terminal().vector_address(vector)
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

pub(in crate::metal::processor::execution) fn park() -> ! {
    (terminal().park)()
}
