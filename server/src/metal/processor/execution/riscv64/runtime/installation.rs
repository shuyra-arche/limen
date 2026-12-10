//! Native supervisor entry admission, installation and readback.

use core::arch::asm;

use crate::metal::{
    interrupt::riscv64::internal::supervisor,
    processor::{
        execution::runtime::{InstallError, RuntimeTrap},
        executor::{
            local,
            riscv64::{entry as machine, local as native},
        },
        treaty::entry::{EntryControl, RuntimeInstallation},
    },
};

use super::super::profile;
use super::capture::vector;

impl RuntimeTrap {
    pub(in crate::metal::processor) fn ordinary_context(&self) -> bool {
        !self.stack().contains(&local::stack_pointer())
    }

    pub(in crate::metal::processor) fn covers_enabled(&self) -> bool {
        supervisor::enabled_covered(
            self.material.sources.software(),
            self.material.sources.timer(),
            self.material.sources.external(),
        )
    }

    pub(in crate::metal::processor) fn stop_ready(&self) -> bool {
        self.material.sources.timer() && supervisor::enabled_covered(false, true, false)
    }

    pub(in crate::metal::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed.vector == self.ordinary_entry().vector && observed.scratch == 0
    }
}

// The original terminal vector remains independent of sscratch.
// The integer save shape and actual supervisor line masks must hold.
unsafe impl RuntimeInstallation for RuntimeTrap {
    type Controls = machine::Entry;

    fn qualified(&self) -> bool {
        profile::integer(machine::status()) && supervisor::all_masked()
    }

    fn required(&self) -> Self::Controls {
        machine::Entry {
            vector: vector as *const () as usize,
            scratch: self.material.stack.top(),
        }
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        let resident = native::trap_storage_address();
        if resident == 0 {
            return Err(InstallError::Context);
        }
        if self
            .material
            .panic
            .as_ref()
            .is_some_and(|panic| !panic.admit())
        {
            return Err(InstallError::Context);
        }
        // The common installer holds the one-time claim on this ordinary
        // Executor. Bind its actual resident before any control is written.
        unsafe { self.material.bind_resident(resident) };
        let entry = self.required();
        // The old vector uses its independent terminal stack without consulting
        // sscratch. After stvec changes, the new vector has its full stack.
        unsafe {
            asm!(
                "csrw sscratch, {stack}",
                "csrw stvec, {vector}",
                stack = in(reg) entry.scratch,
                vector = in(reg) entry.vector,
                options(nostack),
            );
        }
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        machine::Native::observe()
    }
}
