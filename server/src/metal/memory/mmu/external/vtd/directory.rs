//! Resident root and context-page storage for one PCI bus.

use super::{
    Error,
    binding::{Binding, Sequence},
    translation::{Format, Visibility},
};
use limen_treaty::model::PhysicalAddress;

/// One architectural root or context table. Both have 256 sixteen-byte entries.
#[repr(C, align(4096))]
pub struct Table([[u64; 2]; 256]);

impl Table {
    pub const EMPTY: Self = Self([[0; 2]; 256]);
}

/// Root and context-page custody for one admitted PCI bus. Hardware storage
/// and its independently retired descendants outlive outstanding effects.
pub struct Storage<'a> {
    pub bus: u8,
    pub root: (&'a mut Table, PhysicalAddress),
    pub contexts: (&'a mut Table, PhysicalAddress),
    pub bindings: &'a mut [Option<Binding>],
    pub sequence: &'a mut Sequence,
}

impl Storage<'_> {
    /// Qualify the original root/context pages and their resident records.
    pub(super) fn validate(&self, format: Format) -> Result<(), Error> {
        if format.page(self.root.1).is_none()
            || format.page(self.contexts.1).is_none()
            || self.root.1 == self.contexts.1
        {
            return Err(Error::Root);
        }
        if self.bindings.is_empty() || self.bindings.len() > self.contexts.0.0.len() {
            return Err(Error::Capacity);
        }
        if self.bindings.iter().any(Option::is_some)
            || self.root.0.0.iter().any(|entry| *entry != [0; 2])
            || self.contexts.0.0.iter().any(|entry| *entry != [0; 2])
        {
            return Err(Error::Occupied);
        }
        Ok(())
    }

    pub(super) fn contains_root(&self, root: PhysicalAddress) -> bool {
        root == self.root.1 || root == self.contexts.1
    }

    pub(super) fn context_vacant(&self, requester: u16) -> bool {
        self.contexts.0.0[usize::from(requester as u8)] == [0; 2]
    }

    /// Publish the already qualified root and its retained context page.
    pub(super) fn publish_root(&mut self, entry: [u64; 2], visibility: &Visibility) {
        self.root.0.0[usize::from(self.bus)] = entry;
        visibility.publish(&*self.contexts.0);
        visibility.publish(&*self.root.0);
    }

    /// Publish the context words in the original validity order.
    pub(super) fn publish_context(
        &mut self,
        requester: u16,
        entry: [u64; 2],
        visibility: &Visibility,
    ) {
        let target = &mut self.contexts.0.0[usize::from(requester as u8)];
        target[1] = entry[1];
        visibility.publish(target);
        target[0] = entry[0];
        visibility.publish(target);
    }

    /// Withdraw only the exact original entry, without clearing unrelated
    /// or unexpectedly changed words. The controller owns the pending effect.
    pub(super) fn withdraw_context(
        &mut self,
        requester: u16,
        expected: Option<[u64; 2]>,
        visibility: &Visibility,
    ) -> bool {
        let target = &mut self.contexts.0.0[usize::from(requester as u8)];
        if Some(*target) != expected {
            return false;
        }
        *target = [0; 2];
        visibility.publish(target);
        true
    }
}

impl Format {
    pub(super) fn root_entry(self, context: PhysicalAddress) -> Option<[u64; 2]> {
        Some([self.page(context)? | 1, 0])
    }

    pub(super) fn context_entry(self, root: PhysicalAddress, domain: u16) -> Option<[u64; 2]> {
        // DID zero is reserved on caching-mode implementations.
        if domain == 0 || u32::from(domain) >= self.domain_limit {
            return None;
        }
        Some([self.page(root)? | 1, (u64::from(domain) << 8) | 1])
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/metal/memory/mmu/x86_64/external/vtd/directory.rs"]
mod tests;
