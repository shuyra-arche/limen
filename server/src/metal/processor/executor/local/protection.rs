//! Associate the original Server synchronization supply with a machine window.

#[cfg(limen_target)]
use super::super::native_protection::Native;
use super::Executor;
#[cfg(all(test, not(limen_target)))]
use super::native::Native;
use crate::metal::sync::local::LocalSync;

#[cfg(any(limen_target, test))]
pub(super) type LocalProtection = metal::processor::LocalProtection<Native>;

/// A protected window belonging to the current verified Server executor.
#[must_use]
pub(in crate::metal) struct Protection {
    local: &'static Executor,
    #[cfg(any(limen_target, test))]
    machine: metal::processor::Protection<'static, Native>,
}

impl Protection {
    /// The fixed Server synchronization record associated at native admission.
    pub(in crate::metal) fn synchronization(&self) -> Option<&'static LocalSync> {
        self.local.synchronization.get().copied()
    }

    pub(in crate::metal::processor) fn is_outer(&self) -> bool {
        #[cfg(any(limen_target, test))]
        {
            self.machine.is_outer()
        }
        #[cfg(not(any(limen_target, test)))]
        {
            false
        }
    }
}

#[cfg(any(limen_target, test))]
impl Executor {
    /// # Safety
    /// The caller has just verified this CPU's installed ordinary entry.
    pub(in crate::metal::processor) unsafe fn acquire_protection(&'static self) -> Protection {
        Protection {
            local: self,
            machine: unsafe { self.protection.acquire() },
        }
    }
}
