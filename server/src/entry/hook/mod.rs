//! The semantic entry for a captured same-level interrupt.

use crate::metal::processor::treaty::{Capture, Entry, Handler, Interrupt};

/// Permanent, same-image binding of the actual receiver owner and its matching
/// handling function. The capture borrows only the current machine layer.
/// Any obligation surviving the callback belongs to the original owner.
pub struct Binding<Owner> {
    owner: Owner,
    interrupt: for<'frame> fn(&Owner, Interrupt<'frame>),
}

impl<Owner: Sync + 'static> Binding<Owner> {
    pub const fn new(owner: Owner, interrupt: for<'frame> fn(&Owner, Interrupt<'frame>)) -> Self {
        Self { owner, interrupt }
    }

    /// The owner may also be used through its ordinary access contract.
    pub const fn owner(&self) -> &Owner {
        &self.owner
    }

    pub const fn entry(&'static self) -> Entry {
        Entry::new(self)
    }
}

impl<Owner: Sync + 'static> Handler for Binding<Owner> {
    fn handle(&self, capture: Capture<'_>) {
        match capture {
            Capture::Interrupt(interrupt) => (self.interrupt)(&self.owner, interrupt),
        }
    }
}
