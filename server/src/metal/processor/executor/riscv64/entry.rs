use core::arch::asm;

use crate::metal::{
    interrupt::riscv64::internal::supervisor,
    memory::mmu::internal::riscv64::context::Context,
    processor::{
        description::riscv64::status::Status,
        execution::{riscv64::terminal::trap, terminal::trap as diagnostic},
        treaty::entry::EntryControl,
    },
};

// Both entries establish supervisor state before using either stack.
macro_rules! establish_supervisor {
    () => {
        r#"
        csrci sstatus, {interrupt_enable}
        csrw sie, zero
        li t0, {extensions}
        csrc sstatus, t0
        .option push
        .option norelax
        la gp, __global_pointer$
        .option pop
        mv tp, zero
        "#
    };
}

pub(in crate::metal) use establish_supervisor;

pub(in crate::metal) fn status() -> Status {
    let bits;
    unsafe { asm!("csrr {}, sstatus", out(reg) bits, options(nomem, nostack)) };
    Status::from_bits(bits)
}

/// Native entry controls, not a software lifecycle state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::metal) struct Entry {
    pub(in crate::metal) vector: usize,
    pub(in crate::metal) scratch: usize,
}

/// The selected native entry-control implementation.
pub(in crate::metal::processor) struct Native;

// The entry readback and initial requirements describe the actual native profile.
unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        let (vector, scratch): (usize, usize);
        unsafe {
            asm!(
                "csrr {vector}, stvec",
                "csrr {scratch}, sscratch",
                vector = out(reg) vector,
                scratch = out(reg) scratch,
                options(nomem, nostack),
            );
        }
        Some(Entry { vector, scratch })
    }

    fn initial() -> Option<Self::Controls> {
        let status = status();
        if !status.masked()
            || !status.extensions_off()
            || !supervisor::all_masked()
            || Context::current() != Some(Context::BARE)
        {
            return None;
        }
        Some(Entry {
            vector: trap as *const () as usize,
            scratch: (&raw const diagnostic::TOP).addr(),
        })
    }
}
