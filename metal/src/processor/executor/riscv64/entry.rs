pub(crate) use crate::processor::entry::riscv64::Entry;

use crate::{
    interrupt::riscv64::internal::supervisor,
    memory::mmu::internal::riscv64::context::Context,
    processor::{
        description::riscv64::status::Status, execution::dispatch_riscv64::terminal,
        treaty::entry::EntryControl,
    },
};

pub(crate) fn status() -> Status {
    Status::from_bits(super::minor::startup().status())
}

/// Qualify the Image's native entry against the Server's admission rules.
pub(in crate::processor) struct Native;

unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        Some(super::minor::startup().observe())
    }

    fn initial() -> Option<Self::Controls> {
        initial_in(Context::BARE)
    }
}

pub(in crate::processor::executor) fn initial_in(expected: Context) -> Option<Entry> {
    let status = status();
    if !status.masked()
        || !status.extensions_off()
        || !supervisor::all_masked()
        || Context::current() != Some(expected)
    {
        return None;
    }
    Some(terminal::entry())
}
