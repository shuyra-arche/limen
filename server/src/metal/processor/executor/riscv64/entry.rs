pub(in crate::metal) use metal::processor::entry::riscv64::Entry;

use crate::metal::{
    interrupt::riscv64::internal::supervisor,
    memory::mmu::internal::riscv64::context::Context,
    processor::{
        description::riscv64::status::Status, execution::riscv64::terminal,
        treaty::entry::EntryControl,
    },
};

pub(in crate::metal) fn status() -> Status {
    Status::from_bits(super::minor::startup().status())
}

/// Qualify the Image's native entry against the Server's admission rules.
pub(in crate::metal::processor) struct Native;

unsafe impl EntryControl for Native {
    type Controls = Entry;

    fn observe() -> Option<Self::Controls> {
        Some(super::minor::startup().observe())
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
        Some(terminal::entry())
    }
}
