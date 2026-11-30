//! Local Hart translation control through the supervisor SATP register.

use crate::metal::memory::mmu::internal::{
    InternalFormat, native_installation::NativeInstallation,
};

use core::arch::asm;
use limen_treaty::model::PhysicalAddress;

use super::{
    context::Context,
    description::{MaximumMode, RiscvMmu},
};
use crate::metal::{
    memory::mmu::treaty::{Context as PreparedContext, LocalContext, SwitchError},
    processor::{executor::riscv64::entry::status, treaty::try_current_processor},
};

/// Order the publishing hart's instruction fetch after prior image stores.
#[cfg(limen_cooperative)]
pub(in crate::metal::memory::mmu::internal) fn synchronize_instructions() {
    unsafe { asm!("fence.i", options(nostack)) };
}

impl Context {
    pub fn current() -> Option<Self> {
        Self::from_bits(read())
    }
}

/// Bind the original Hart's ASID-zero SATP installation authority.
///
/// # Safety
/// The caller controls SATP exclusively on this described Hart and
/// establishes the actual supervisor environment. Preserve this
/// qualification through all switches and old translation obligations.
pub unsafe fn admit_context(description: RiscvMmu<'_>) -> Result<LocalContext<'_>, SwitchError> {
    let hart = usize::try_from(description.hart()).map_err(|_| SwitchError::Scope)?;
    NativeRoot::check(hart)?;
    let native = NativeRoot { description };
    let current = Context::current().ok_or(SwitchError::Current)?;
    if !native.supports(current, current) {
        return Err(SwitchError::Scope);
    }
    Ok(LocalContext::bind(hart, native, current))
}

pub(in crate::metal::memory::mmu) struct NativeRoot<'a> {
    description: RiscvMmu<'a>,
}

unsafe impl NativeInstallation for NativeRoot<'_> {
    type Controls = Context;
    type Profile = MaximumMode;
    type Preparation = Context;

    fn check(hart: usize) -> Result<(), SwitchError> {
        if try_current_processor().is_none_or(|binding| binding.get() != hart) || !status().masked()
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }

    fn profile(&self) -> MaximumMode {
        self.description.maximum()
    }

    unsafe fn observe() -> Context {
        // Preserve actual readback, including unsupported values. Even an
        // unexpected read leaves the original pending operation intact.
        Context(read())
    }

    fn physical_root(&self, context: Context) -> Option<PhysicalAddress> {
        context.root()
    }

    fn supports(&self, _previous: Context, requested: Context) -> bool {
        requested
            .mode()
            .is_none_or(|mode| self.profile().supports(mode))
    }

    fn prepare(&self, previous: Context, input: Context) -> Option<Context> {
        self.supports(previous, input).then_some(input)
    }

    fn prepare_table(
        &self,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        let InternalFormat::Riscv64(format) = table else {
            return None;
        };
        if previous != Context::BARE {
            return None;
        }
        self.prepare(previous, Context::paged(format, root)?)
    }

    #[cfg(limen_cooperative)]
    unsafe fn order_table() {
        unsafe { asm!("fence rw, w", options(nostack)) };
    }

    #[cfg(limen_cooperative)]
    unsafe fn synchronize_tree() {
        unsafe {
            asm!(
                "fence rw, rw",
                "sfence.vma x0, x0",
                "fence rw, rw",
                options(nostack)
            );
        }
    }

    #[cfg(limen_cooperative)]
    unsafe fn synchronize_leaf(address: limen_treaty::model::InternalAddress) {
        unsafe {
            asm!("fence rw, rw", "sfence.vma {address}, x0", "fence rw, rw",
                address = in(reg) address.get(), options(nostack));
        }
    }

    unsafe fn install(&self, next: Context) {
        // All supported paged contexts share ASID zero.
        unsafe {
            asm!("sfence.vma x0, x0", "csrw satp, {next}", "sfence.vma x0, x0",
                next = in(reg) next.bits(), options(nostack));
        }
    }
}

fn read() -> u64 {
    let bits;
    unsafe {
        asm!("csrr {}, satp", out(reg) bits, options(nostack, nomem));
    }
    bits
}

impl LocalContext<'_> {
    /// Qualify the exact retained Bare or ASID-zero paged context.
    ///
    /// # Safety
    /// The original owner supplies this exact context and has checked
    /// access continuity, table visibility and the native scope conditions.
    pub unsafe fn prepare_context(&self, next: Context) -> Result<PreparedContext, SwitchError> {
        self.prepare_native(next)
    }
}
