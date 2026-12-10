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
    unsafe { admit(description, None) }
}

/// Bind the exact live early root as predecessor of the first owned root.
///
/// # Safety
/// The caller owns the original boot root and the entire local SATP scope.
/// The root and every live reference in the original tree remain retained
/// until replacement is confirmed and independently settled. The caller
/// establishes continuity of the actual code, stacks, handlers and working
/// data under both roots. A numeric context is not that qualification.
pub unsafe fn admit_boot_successor(
    description: RiscvMmu<'_>,
    original: Context,
) -> Result<LocalContext<'_>, SwitchError> {
    if original.mode() != Some(super::format::Format::Sv39) {
        return Err(SwitchError::Scope);
    }
    unsafe { admit(description, Some(original)) }
}

unsafe fn admit(
    description: RiscvMmu<'_>,
    boot: Option<Context>,
) -> Result<LocalContext<'_>, SwitchError> {
    let hart = usize::try_from(description.hart()).map_err(|_| SwitchError::Scope)?;
    NativeRoot::check(hart)?;
    let native = NativeRoot { description, boot };
    let current = Context::current().ok_or(SwitchError::Current)?;
    if boot.is_some_and(|original| original != current) {
        return Err(SwitchError::Current);
    }
    if !native.supports(current, current) {
        return Err(SwitchError::Scope);
    }
    Ok(LocalContext::bind(hart, native, current))
}

pub(in crate::metal::memory::mmu) struct NativeRoot<'a> {
    description: RiscvMmu<'a>,
    boot: Option<Context>,
}

impl NativeRoot<'_> {
    pub(in crate::metal::memory::mmu::internal) fn boot_predecessor(&self) -> Option<Context> {
        self.boot
    }

    pub(in crate::metal::memory::mmu::internal) fn forget_boot_predecessor(&mut self) {
        self.boot = None;
    }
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

    unsafe fn observe() -> Result<Context, SwitchError> {
        // Preserve actual readback, including unsupported values. Even an
        // unexpected read leaves the original pending operation intact.
        Ok(Context(read()))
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
        if previous != Context::BARE
            && (self.boot != Some(previous)
                || previous.mode() != Some(format)
                || previous.root() == Some(root))
        {
            return None;
        }
        self.prepare(previous, Context::paged(format, root)?)
    }

    unsafe fn order_table(&self) {
        unsafe { asm!("fence rw, w", options(nostack)) };
    }

    unsafe fn synchronize_tree(&self) {
        unsafe {
            asm!(
                "fence rw, rw",
                "sfence.vma x0, x0",
                "fence rw, rw",
                options(nostack)
            );
        }
    }

    unsafe fn synchronize_instructions(&self) {
        unsafe { asm!("fence.i", options(nostack)) };
    }

    unsafe fn synchronize_leaf(&self, address: limen_treaty::model::InternalAddress) {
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
    // Binding from a live owned predecessor supplies a stronger qualification
    // than the Bare / early-boot table preparation path.
    pub(in crate::metal::memory::mmu::internal) fn prepare_owned_successor(
        &self,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Result<PreparedContext, SwitchError> {
        let (_, previous) = self.confirmed_native()?;
        let InternalFormat::Riscv64(format) = table else {
            return Err(SwitchError::Scope);
        };
        if previous.mode() != Some(format) || previous.root() == Some(root) {
            return Err(SwitchError::Scope);
        }
        let next = Context::paged(format, root).ok_or(SwitchError::Scope)?;
        self.prepare_native(next)
    }

    /// Qualify the exact retained Bare or ASID-zero paged context.
    ///
    /// # Safety
    /// The original owner supplies this exact context and has checked
    /// access continuity, table visibility and the native scope conditions.
    pub unsafe fn prepare_context(&self, next: Context) -> Result<PreparedContext, SwitchError> {
        self.prepare_native(next)
    }
}
