//! Replace the Major's original entry observation after the native boot jump.
use super::{Entry, InitialEntry, installed, machine, stack_pointer};
use crate::{
    interrupt::treaty::reception::supervisor,
    memory::mmu::internal::riscv64::{context::Context, format::Format},
    processor::{executor::backend::entry::status, treaty::entry::EntryControl},
};
use core::{ops::Range, ptr};

/// Retains the original initial entry across the masked address transition.
#[must_use]
pub struct BootEntry {
    initial: InitialEntry,
    original: Entry,
    current: Context,
    vector: usize,
    stack: Range<usize>,
}

impl InitialEntry {
    /// Arm the exact stable stack and direct vector while the original
    /// processor association is still observable. No controls change here.
    ///
    /// # Safety
    /// The caller owns and retains both complete entry paths, including the
    /// original scratch and emergency stack, and keeps this processor masked
    /// and out of ordinary use until the actual transition is confirmed.
    pub unsafe fn prepare_boot_entry(
        self,
        current: Context,
        vector: usize,
        stack: Range<usize>,
    ) -> Result<BootEntry, Self> {
        if !self.is_current()
            || !status().masked()
            || !supervisor::all_masked()
            || Context::current() != Some(Context::BARE)
            || current.mode() != Some(Format::Sv39)
            || vector == 0
            || !vector.is_multiple_of(4)
            || stack.is_empty()
            || !stack.end.is_multiple_of(16)
            || self.local.protection().depth().is_some()
            || self.local.runtime.get().is_some()
            || self.local.dispatcher.get().is_some()
        {
            return Err(self);
        }
        let original = self.local.entry.get().expect("verified Major entry");
        Ok(BootEntry {
            initial: self,
            original,
            current,
            vector,
            stack,
        })
    }
}

impl BootEntry {
    /// Publish only the actually observed replacement of the original entry.
    /// A mismatch does not reopen the original entry or consume the plan.
    pub fn confirm(self) -> Result<InitialEntry, Self> {
        let local = self.initial.local;
        let Some(resident) = installed() else {
            return Err(self);
        };
        let Some(observed) = machine::Native::observe() else {
            return Err(self);
        };
        if !ptr::eq(local, &resident.executor)
            || !status().masked()
            || !supervisor::all_masked()
            || Context::current() != Some(self.current)
            || observed.vector != self.vector
            || observed.scratch != self.original.native.scratch
            || !self.stack.contains(&stack_pointer())
            || !local
                .entry
                .get()
                .is_some_and(|entry| entry.native == self.original.native)
            || local.protection().depth().is_some()
            || local.runtime.get().is_some()
            || local.dispatcher.get().is_some()
        {
            return Err(self);
        }
        local.entry.set(Some(Entry {
            native: observed,
            ..self.original
        }));
        Ok(self.initial)
    }
}
