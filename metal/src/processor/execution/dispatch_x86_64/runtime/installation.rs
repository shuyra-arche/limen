//! Claim the resident runtime and publish only a confirmed native installation.

use core::{mem::MaybeUninit, sync::atomic::Ordering};

use crate::processor::{
    description::x86_64::status,
    execution::{
        runtime::{InstallError, RuntimeTrap},
        terminal::Terminal,
    },
    executor::{backend::entry as machine, local},
    treaty::{
        ProcessorId,
        entry::{EntryControl, RuntimeInstallation},
    },
};

use super::super::{execution, terminal};

const FIRST_EXTERNAL: u8 = 32;
impl RuntimeTrap {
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
unsafe impl RuntimeInstallation for super::Material {
    type Controls = machine::Entry;

    fn ordinary_context(&self) -> bool {
        self.matches() && !self.on_exception_stack(local::stack_pointer())
    }

    fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed == self.required() && self.matches() && masked()
    }

    fn stop_ready(&self) -> bool {
        profile_ready() && self.ordinary_context()
    }

    fn qualified(&self) -> bool {
        let early = terminal::idt();
        let expected = machine::Entry {
            base: early.base,
            limit: early.limit,
        };
        self.vector >= FIRST_EXTERNAL
            && machine::Native::observe() == Some(expected)
            && profile_ready()
    }

    fn required(&self) -> Self::Controls {
        self.entry()
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        if self.published.load(Ordering::Acquire) {
            return Err(InstallError::Occupied);
        }
        let local = local::ordinary_local().ok_or(InstallError::Context)?;
        unsafe { self.idt.panic_word.get().write(local.panic_word()) };
        let layout = unsafe { (execution().install_tables)(&self.tables(), installation_failed) }
            .ok_or(InstallError::Context)?;
        unsafe { self.layout.get().write(MaybeUninit::new(layout)) };
        self.published.store(true, Ordering::Release);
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
