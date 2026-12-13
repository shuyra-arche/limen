//! Native EL1 entry admission, installation and readback.

use crate::processor::{
    execution::runtime::InstallError,
    executor::backend::entry as machine,
    treaty::entry::{EntryControl, RuntimeInstallation},
};

use super::super::{execution, terminal};

// The trusted caller retains SP_EL0, VBAR_EL1, both vector tables and the
// base FP/SIMD profile. Unaffected slots continue to use Terminal.
unsafe impl RuntimeInstallation for super::Material {
    type Controls = machine::Entry;

    fn ordinary_context(&self) -> bool {
        let observed = unsafe { (execution().ordinary_irq_stack)() };
        observed == Some(self.stack.top())
    }

    fn interrupt_context(&self, observed: machine::Entry) -> bool {
        unsafe { (execution().ordinary_irq_stack)() }.is_none() && observed == self.required()
    }

    fn stop_ready(&self) -> bool {
        machine::masked_stack() && profile_ready() && self.ordinary_context()
    }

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
        unsafe { (native.install)(self.stack.top(), native.vectors) };
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        let observed = machine::Native::observe()?;
        self.ordinary_context().then_some(observed)
    }
}

fn profile_ready() -> bool {
    (unsafe { (execution().maskable)() }) && unsafe { (execution().profile_ready)() }
}
