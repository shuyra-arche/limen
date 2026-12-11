//! Native EL1 entry admission, installation and readback.

use crate::metal::processor::{
    execution::runtime::{InstallError, RuntimeTrap},
    executor::aarch64::entry as machine,
    treaty::entry::{EntryControl, RuntimeInstallation},
};

use super::super::{execution, profile, terminal};

impl RuntimeTrap {
    pub(in crate::metal::processor) fn stop_ready(&self) -> bool {
        machine::masked_stack() && profile_ready() && self.ordinary_context()
    }

    pub(in crate::metal::processor) fn ordinary_context(&self) -> bool {
        let observed = unsafe { (execution().ordinary_irq_stack)() };
        observed == Some(self.material.stack.top())
    }

    pub(in crate::metal::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        unsafe { (execution().ordinary_irq_stack)() }.is_none() && observed == self.ordinary_entry()
    }
}

// The trusted caller retains SP_EL0, VBAR_EL1, both vector tables and the
// base FP/SIMD profile. Unaffected slots continue to use Terminal.
unsafe impl RuntimeInstallation for RuntimeTrap {
    type Controls = machine::Entry;

    fn qualified(&self) -> bool {
        machine::masked_stack()
            && profile_ready()
            && machine::Native::observe()
                == Some(machine::Entry {
                    vector: terminal::vectors() as *const () as usize,
                })
    }

    fn required(&self) -> Self::Controls {
        machine::Entry {
            vector: execution().vectors as *const () as usize,
        }
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        // The independent IRQ stack becomes available before selecting the vectors.
        let native = execution();
        unsafe { (native.install)(self.material.stack.top(), native.vectors) };
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        let observed = machine::Native::observe()?;
        self.ordinary_context().then_some(observed)
    }
}

fn profile_ready() -> bool {
    (unsafe { (execution().maskable)() }) && profile::ready()
}
