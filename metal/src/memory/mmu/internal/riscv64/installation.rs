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

impl crate::memory::mmu::internal::user_buffer::UserBuffer for Domain {
    const SUPPORTED: bool = true;

    fn appoint<const N: usize, M: crate::memory::mmu::treaty::TableMaterial>(
        usage: &crate::memory::mmu::internal::Usage<'_, '_, M>,
        (address, owned): (crate::model::InternalAddress, crate::model::PhysicalRange),
        write: bool,
        mode: M::Mode,
    ) -> Result<usize, crate::memory::mmu::table::TableError<M::Error>> {
        usage.user_words::<N>(address, owned, write, true, mode)
    }

    unsafe fn read_initial<const N: usize>(address: usize) -> Option<[u64; N]> {
        super::user::words::copy_profile()
            .then(|| unsafe { super::user::words::load_words(address) })
    }

    unsafe fn write_initial(address: usize, words: &[u64]) -> bool {
        if !super::user::words::copy_profile() {
            return false;
        }
        unsafe { super::user::words::store_words(address, words) };
        true
    }

    fn accepts_word(address: u64) -> bool {
        address != 0 && address < 1 << 38 && address.is_multiple_of(8)
    }

    unsafe fn copy_word(
        context: crate::memory::mmu::treaty::Context,
        address: u64,
        write: Option<u64>,
    ) -> Option<u64> {
        unsafe { super::user::words::copy_view_word(context, address, write) }
    }
}
