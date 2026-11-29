//! Exclusive installation and publication of one permanent runtime entry.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::metal::{
    platform::handoff::terminal_for_trap,
    processor::{executor::local, treaty::entry::RuntimeInstallation},
};

use super::super::backend::runtime::Material;
use super::{Capture, Entry};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallError {
    Context,
    Occupied,
}

/// A permanent runtime entry and its exact selected native material.
/// Claiming storage and publishing the admitted Executor are distinct facts.
pub struct RuntimeTrap {
    pub(in crate::metal::processor::execution) material: Material,
    claimed: AtomicBool,
    entry: Entry,
}

impl RuntimeTrap {
    pub(in crate::metal::processor::execution) const fn from_material(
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
    /// On riscv64 retain supervisor tp, keep extensions Off and use only the
    /// configured supervisor sources; no User entry is admitted. On AArch64
    /// keep EL1h, base FP/SIMD, FEAT_NMI disabled and SP_EL0 reserved. On
    /// x86_64 keep CPL0, base x87/SSE, CET disabled, trusted GS and the
    /// original GDT mapped by its startup owner for later minor launch. No
    /// caller may repurpose
    /// the permanent material while an entry can still reach it.
    pub unsafe fn install(&'static self) -> Result<(), InstallError> {
        let local = local::ordinary_local().ok_or(InstallError::Context)?;
        if local.runtime().is_some() {
            return Err(InstallError::Occupied);
        }
        // The original ordinary controls must qualify before acquiring a
        // mask; acquiring protection must not manufacture that qualification.
        if !self.qualified() {
            return Err(InstallError::Context);
        }
        let protection = unsafe { local.acquire_protection() };
        if !protection.is_outer() || !self.qualified() {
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

        let expected = self.required();
        if let Err(error) = unsafe { self.apply() } {
            // The scoped native contract permits an ordinary error only
            // before any hardware has taken over this material.
            self.claimed.store(false, Ordering::Release);
            return Err(error);
        }
        if self.observe() != Some(expected) {
            // An uncertain native effect is not a retryable rejection.
            // Retain both entries and their original material and stop.
            terminal_for_trap().reject(format_args!("FAIL Limen runtime entry installation\n"));
        }
        local.publish_runtime(self);
        Ok(())
    }

    pub(in crate::metal::processor) fn ordinary_entry(
        &self,
    ) -> <Self as RuntimeInstallation>::Controls {
        self.required()
    }

    pub(in crate::metal::processor::execution) fn handle(&self, capture: Capture<'_>) {
        self.entry.handle(capture);
    }
}
