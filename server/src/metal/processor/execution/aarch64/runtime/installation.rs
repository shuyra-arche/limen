//! Native EL1 entry admission, installation and readback.

use core::arch::asm;

use crate::metal::processor::{
    description::aarch64::status::StackSelect,
    execution::runtime::{InstallError, RuntimeTrap},
    executor::aarch64::entry as machine,
    treaty::entry::{EntryControl, RuntimeInstallation},
};

use super::super::{profile, terminal};
use super::capture::vectors;

// When FEAT_NMI is absent, these SCTLR_EL1 fields are RES0.
const NMI_CONTROLS: u64 = (1 << 61) | (1 << 62);

impl RuntimeTrap {
    pub(in crate::metal::processor) fn stop_ready(&self) -> bool {
        machine::masked_stack() && profile_ready() && self.ordinary_context()
    }

    pub(in crate::metal::processor) fn ordinary_context(&self) -> bool {
        if !uses_sp_el1() {
            return false;
        }
        let stack: usize;
        unsafe { asm!("mrs {}, SP_EL0", out(reg) stack, options(nomem, nostack, preserves_flags)) };
        stack == self.material.stack.top()
    }

    pub(in crate::metal::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        !uses_sp_el1() && observed == self.ordinary_entry()
    }
}

// The trusted caller retains SP_EL0, VBAR_EL1, both vector tables and
// the base FP/SIMD profile; unaffected slots continue to use Terminal.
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
            vector: vectors as *const () as usize,
        }
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        let entry = self.required();
        // The old entry runs on SP_EL1 or its separate terminal stack.
        // The new vector can use the independent SP_EL0 before ordinary
        // IRQs are admitted. The unaffected slots still enter the old vector.
        unsafe {
            asm!(
                "msr SP_EL0, {stack}",
                "msr VBAR_EL1, {vector}",
                "isb",
                stack = in(reg) self.material.stack.top(),
                vector = in(reg) entry.vector,
                options(nostack),
            );
        }
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        let observed = machine::Native::observe()?;
        self.ordinary_context().then_some(observed)
    }
}

fn uses_sp_el1() -> bool {
    let select: usize;
    unsafe { asm!("mrs {}, SPSel", out(reg) select, options(nomem, nostack, preserves_flags)) };
    StackSelect::from_bits(select).uses_sp_el1()
}

fn profile_ready() -> bool {
    let control: u64;
    unsafe {
        asm!("mrs {}, SCTLR_EL1", out(reg) control, options(nomem, nostack, preserves_flags))
    };
    control & NMI_CONTROLS == 0 && profile::ready()
}
