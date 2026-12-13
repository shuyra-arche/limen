//! Native supervisor entry admission, installation and readback.

use crate::{
    interrupt::riscv64::internal::supervisor,
    processor::{
        execution::runtime::{InstallError, RuntimeTrap},
        executor::{
            backend::{entry as machine, local as native},
            local,
        },
        treaty::entry::{EntryControl, RuntimeInstallation},
    },
};

use super::super::execution;

impl RuntimeTrap {
    pub(in crate::processor) fn covers_enabled(&self) -> bool {
        supervisor::enabled_covered(
            self.material.sources.software(),
            self.material.sources.timer(),
            self.material.sources.external(),
        )
    }
}

// The original terminal vector remains independent of sscratch.
// The integer save shape and actual supervisor line masks must hold.
unsafe impl RuntimeInstallation for super::Material {
    type Controls = machine::Entry;

    fn ordinary_context(&self) -> bool {
        !self.stack.range().contains(&local::stack_pointer())
    }

    fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed.vector == self.required().vector && observed.scratch == 0
    }

    fn stop_ready(&self) -> bool {
        self.sources.timer() && supervisor::enabled_covered(false, true, false)
    }

    fn qualified(&self) -> bool {
        (execution().integer)(machine::status()) && supervisor::all_masked()
    }

    fn required(&self) -> Self::Controls {
        machine::Entry {
            vector: execution().vector as *const () as usize,
            scratch: self.stack.top(),
        }
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        let resident = native::trap_storage_address();
        if resident == 0 {
            return Err(InstallError::Context);
        }
        if self.panic.as_ref().is_some_and(|panic| !panic.admit()) {
            return Err(InstallError::Context);
        }
        // The common installer holds the one-time claim on this ordinary
        // Executor. Bind its actual resident before any control is written.
        unsafe { self.bind_resident(resident) };
        unsafe { (execution().install)(self.required()) };
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        machine::Native::observe()
    }
}
