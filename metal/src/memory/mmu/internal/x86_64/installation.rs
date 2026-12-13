//! Admission inputs for the local control ABI. The selected image owns all native decisions.
use super::format::Format;
pub use super::{context::Controls, format::Format as Profile};
use crate::memory::mmu::{
    internal::control::Domain,
    treaty::{LocalContext, SwitchError},
};
use crate::{
    memory::mmu::{native_ops::x86_translation, treaty::Context},
    model::PhysicalAddress,
};
pub type Predecessor = core::convert::Infallible;
pub type Preparation = PhysicalAddress;
pub struct Admission {
    pub user_branches: bool,
}
impl Controls {
    /// # Safety
    /// Execute with privileged CR and MSR access on the intended processor.
    pub unsafe fn current() -> Self {
        let original = unsafe { (x86_translation().controls)() };
        Self {
            cr0: original.cr0,
            cr3: original.cr3,
            cr4: original.cr4,
            efer: original.efer,
            pat: original.pat,
        }
    }
}
/// Bind this processor's four-level, untagged CR3 installation authority.
///
/// # Safety
/// The caller owns the local root registers and PAT exclusively, with
/// physical address modifiers excluded. Keep that ownership, effective
/// memory types and all affected table storage live through retirement.
pub unsafe fn admit_root(processor: usize) -> Result<(LocalContext<'static>, Format), SwitchError> {
    unsafe {
        Domain::admit(
            processor,
            Admission {
                user_branches: false,
            },
        )
    }
}

/// Admit an owned root whose private branches can lead to explicit User
/// leaves. Borrowed firmware branches still exclude User at the root.
///
/// # Safety
/// The requirements of `admit_root` apply. The trusted owner must separately
/// establish the exact User leaves and retain their protection and backing.
pub unsafe fn admit_user_root(
    processor: usize,
) -> Result<(LocalContext<'static>, Format), SwitchError> {
    unsafe {
        Domain::admit(
            processor,
            Admission {
                user_branches: true,
            },
        )
    }
}

impl LocalContext<'_> {
    /// Qualify a retained root for the original native controls and format.
    ///
    /// # Safety
    /// The original owner supplies this exact live root and has checked
    /// access continuity, table visibility and the native scope conditions.
    pub unsafe fn prepare_root(&self, root: PhysicalAddress) -> Result<Context, SwitchError> {
        self.prepare_native(root)
    }
}

impl crate::memory::mmu::internal::user_buffer::UserBuffer for Domain {}
