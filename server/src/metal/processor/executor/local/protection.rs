//! Associate the original consumer supply with a machine window.

use super::Executor;
use core::any::Any;

/// A protected window belonging to the current verified executor.
#[must_use]
pub struct Protection {
    local: &'static Executor,
    #[cfg(limen_target)]
    machine: metal::processor::Protection<'static>,
}

impl Protection {
    /// The fixed consumer record associated at native admission.
    pub fn participant<T: Any>(&self) -> Option<&'static T> {
        self.local
            .material
            .get()
            .and_then(|material| material.participant.downcast_ref())
    }

    pub(in crate::metal::processor) fn is_outer(&self) -> bool {
        #[cfg(limen_target)]
        {
            self.machine.is_outer()
        }
        #[cfg(not(limen_target))]
        {
            false
        }
    }
}

#[cfg(limen_target)]
impl Executor {
    /// # Safety
    /// The caller has just verified this CPU's installed ordinary entry.
    pub(in crate::metal::processor) unsafe fn acquire_protection(&'static self) -> Protection {
        Protection {
            local: self,
            machine: unsafe { self.protection().acquire() },
        }
    }
}
