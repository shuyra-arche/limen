//! Admission inputs for the local control ABI. The selected image owns all native decisions.
pub use super::{context::Context as Controls, description::MaximumMode as Profile};
use super::{context::Context, description::RiscvMmu};
use crate::memory::mmu::{
    internal::control::Domain,
    treaty::{LocalContext, SwitchError},
};
use crate::memory::mmu::{
    internal::native_installation::NativeInstallation, treaty::Context as PreparedContext,
};
pub type Predecessor = Context;
pub type Preparation = Context;
pub struct Admission {
    pub maximum: Profile,
    pub original: Option<Context>,
}

impl Context {
    pub fn current() -> Option<Self> {
        Self::from_bits(unsafe { Domain::observe().ok()? }.bits())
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
    unsafe { admit(description, Some(original)) }
}

unsafe fn admit(
    description: RiscvMmu<'_>,
    original: Option<Context>,
) -> Result<LocalContext<'_>, SwitchError> {
    let hart = usize::try_from(description.hart()).map_err(|_| SwitchError::Scope)?;
    unsafe {
        Domain::admit(
            hart,
            Admission {
                maximum: description.maximum(),
                original,
            },
        )
    }
    .map(|(local, _)| local)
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
