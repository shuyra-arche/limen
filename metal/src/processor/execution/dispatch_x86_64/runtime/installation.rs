//! Claim the resident runtime and publish only a confirmed native installation.

use core::{mem::MaybeUninit, sync::atomic::Ordering};

use crate::processor::{
    description::x86_64::status,
    execution::{
        runtime::{InstallError, RuntimeTrap},
        terminal::Terminal,
    },
    executor::{local, x86_64::entry as machine},
    treaty::{
        ProcessorId,
        entry::{EntryControl, RuntimeInstallation},
    },
};

use super::super::{execution, terminal};

const FIRST_EXTERNAL: u8 = 32;
impl RuntimeTrap {
    pub(in crate::processor) fn stop_ready(&self) -> bool {
        profile_ready() && self.ordinary_context()
    }

    pub(in crate::processor) fn ordinary_context(&self) -> bool {
        self.material.matches() && !self.material.on_exception_stack(local::stack_pointer())
    }

    pub(in crate::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed == self.ordinary_entry() && self.material.matches() && masked()
    }

    /// Verify the original entry and exact vector in an ordinary masked window.
    pub fn idle_entry(processor: ProcessorId, vector: u8) -> Option<&'static Self> {
        let local = local::ordinary_local()?;
        let runtime = local.runtime()?;
        (local.identity() == processor && runtime.material.vector == vector && masked())
            .then_some(runtime)
    }
}

// The original GDT/IDT and executable mappings stay resident. Material
// rejects only before LGDT/LTR and retains its native terminal path after
// a partial hardware effect.
unsafe impl RuntimeInstallation for RuntimeTrap {
    type Controls = machine::Entry;

    fn qualified(&self) -> bool {
        let early = terminal::idt();
        let expected = machine::Entry {
            base: early.base,
            limit: early.limit,
        };
        self.material.vector >= FIRST_EXTERNAL
            && machine::Native::observe() == Some(expected)
            && profile_ready()
    }

    fn required(&self) -> Self::Controls {
        self.material.entry()
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        let material = &self.material;
        if material.published.load(Ordering::Acquire) {
            return Err(InstallError::Occupied);
        }
        let local = local::ordinary_local().ok_or(InstallError::Context)?;
        unsafe { material.idt.panic_word.get().write(local.panic_word()) };
        let layout =
            unsafe { (execution().install_tables)(&material.tables(), installation_failed) }
                .ok_or(InstallError::Context)?;
        unsafe { material.layout.get().write(MaybeUninit::new(layout)) };
        material.published.store(true, Ordering::Release);
        Ok(())
    }

    fn observe(&self) -> Option<Self::Controls> {
        let observed = machine::Native::observe()?;
        self.ordinary_context().then_some(observed)
    }
}

fn masked() -> bool {
    let flags = (execution().flags)();
    status::Flags::from_bits(flags).interrupts_masked()
}

fn profile_ready() -> bool {
    unsafe { (execution().profile_ready)(true) }
}

fn installation_failed() -> ! {
    Terminal::early().reject(format_args!("FAIL Limen runtime interrupt tables\n"))
}
