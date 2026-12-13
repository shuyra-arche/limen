//! Exclusive installation and publication of one permanent runtime entry.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::{
    boot::handoff::terminal_for_trap,
    processor::{executor::local, treaty::entry::RuntimeInstallation},
};

use super::super::backend::runtime::Material;
use super::{Capture, Entry};
use crate::processor::executor::backend::entry::Entry as Controls;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallError {
    Context,
    Occupied,
}

/// A permanent runtime entry and its exact selected native material.
/// Claiming storage and publishing the admitted Executor are distinct facts.
#[repr(C)]
pub struct RuntimeTrap {
    pub(in crate::processor::execution) material: Material,
    claimed: AtomicBool,
    entry: Entry,
}

impl RuntimeTrap {
    pub(in crate::processor::execution) const fn from_material(
        material: Material,
        entry: Entry,
    ) -> Self {
        Self {
            material,
            claimed: AtomicBool::new(false),
            entry,
        }
    }

    /// Install the original runtime entry on the current ordinary Executor.
    ///
    /// # Safety
    /// The caller exclusively owns the local entry controls and retains all
    /// old and new code, mapped stacks, tables and handler for their complete
    /// native use. Begin masked and preserve the actual admitted save shape
    /// and local register; supply reception for each enabled source before
    /// permitting delivery. The handler keeps interrupts masked, fits its
    /// stack and settles or retains the original native obligations.
    ///
    /// If supplied, retain the independent Panic stack and its metadata
    /// as supervisor writable storage in the installation root. The stack
    /// must not alias any live ordinary, trap, or emergency material.
    /// Retain that root's identity and mapping for this binding's lifetime;
    /// another root will not use this stack.
    ///
    /// Retain the admitted save shape while these vectors or retained
    /// continuations can be reached. On RV64 retain supervisor tp and use
    /// only configured supervisor sources. Extensions remain Off in the
    /// ordinary profile and may open in a qualified resident Window.
    /// On AArch64 keep EL1h, FEAT_NMI disabled, SP_EL0 reserved and the
    /// admitted CPACR controls and vector lengths stable. On x86_64 keep
    /// CPL0, CET disabled, trusted GS and the admitted XCR0 and IA32_XSS
    /// controls. Preserve the original GDT mapping for later minor launch.
    /// Keep the permanent entry material exclusive while it is reachable.
    pub unsafe fn install(&'static self) -> Result<(), InstallError> {
        let local = local::ordinary_local().ok_or(InstallError::Context)?;
        if local.runtime().is_some() {
            return Err(InstallError::Occupied);
        }
        // The original ordinary controls must qualify before acquiring a
        // mask; acquiring protection must not manufacture that qualification.
        if !self.material.qualified() {
            return Err(InstallError::Context);
        }
        let protection = unsafe { local.acquire_protection() };
        if !protection.is_outer() || !self.material.qualified() {
            return Err(InstallError::Context);
        }
        if local.runtime().is_some()
            || self
                .claimed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Err(InstallError::Occupied);
        }

        let expected = self.material.required();
        if let Err(error) = unsafe { self.material.apply() } {
            // The scoped native contract permits an ordinary error only
            // before any hardware has taken over this material.
            self.claimed.store(false, Ordering::Release);
            return Err(error);
        }
        if self.material.observe() != Some(expected) {
            // An uncertain native effect is not a retryable rejection.
            // Retain both entries and their original material and stop.
            terminal_for_trap().reject(format_args!("FAIL Limen runtime entry installation\n"));
        }
        local.publish_runtime(self);
        Ok(())
    }

    /// Whether an ordinary caller has a confirmed local capture path.
    pub fn installed() -> bool {
        Self::current().is_some()
    }

    /// Observe the actual runtime on this ordinary Executor.
    pub(in crate::processor) fn current() -> Option<&'static Self> {
        local::ordinary_local()?.runtime()
    }

    pub(in crate::processor) fn ordinary_context(&self) -> bool {
        self.material.ordinary_context()
    }

    pub(in crate::processor) fn interrupt_context(&self, observed: Controls) -> bool {
        self.material.interrupt_context(observed)
    }

    pub(in crate::processor) fn stop_ready(&self) -> bool {
        self.material.stop_ready()
    }

    pub(in crate::processor) fn ordinary_entry(&self) -> Controls {
        self.material.required()
    }

    pub(in crate::processor::execution) fn handle(&self, capture: Capture<'_>) {
        self.entry.handle(capture);
    }
}
