//! Trusted entry for captured calls, faults and same-level interrupts.
mod call;

/// Bind a trusted User image to the public routing ABI before founding it.
pub fn user(
    image: metal::processor::treaty::user::Image,
) -> crate::cross::continuation::UserProgram {
    crate::cross::continuation::UserProgram {
        image,
        route: Some(call::routed),
    }
}

use metal::processor::treaty::{Capture, Entry, Handler, Interrupt};

/// Permanent, same-image binding of the actual receiver owner and its matching
/// handling function. The capture borrows only the current machine layer.
/// Any obligation surviving the callback belongs to the original owner.
pub struct Binding<Owner> {
    owner: Owner,
    interrupt: for<'frame> fn(&Owner, Interrupt<'frame>),
    fault: Option<for<'frame> fn(&Owner, metal::processor::treaty::PageFault<'frame>)>,
}

impl<Owner: Sync + 'static> Binding<Owner> {
    pub const fn new(owner: Owner, interrupt: for<'frame> fn(&Owner, Interrupt<'frame>)) -> Self {
        Self {
            owner,
            interrupt,
            fault: None,
        }
    }

    /// Bind the trusted receiver of live synchronous supervisor faults.
    pub const fn with_page_fault(
        mut self,
        fault: for<'frame> fn(&Owner, metal::processor::treaty::PageFault<'frame>),
    ) -> Self {
        self.fault = Some(fault);
        self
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
            Capture::PageFault(fault) => {
                if let Some(receive) = self.fault {
                    receive(&self.owner, fault);
                }
            }
        }
    }
}
