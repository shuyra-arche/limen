use core::arch::asm;

use crate::metal::{
    interrupt::riscv64::internal::supervisor,
    memory::mmu::riscv64::internal::context::Context,
    processor::{
        description::riscv64::status::Status,
        execution::terminal::{riscv64::trap, trap as diagnostic},
        executor::local,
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

pub(in crate::metal::processor::executor) fn verify() -> Option<local::Entry> {
    let status = status();
    if !status.masked()
        || !status.extensions_off()
        || !supervisor::all_masked()
        || Context::current() != Some(Context::BARE)
    {
        return None;
    }
    local::Entry::admit(
        Entry {
            vector: trap as *const () as usize,
            scratch: (&raw const diagnostic::TOP).addr(),
        },
        diagnostic::stack_range(),
    )
}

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

pub(in crate::metal) fn entry() -> Option<Entry> {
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
