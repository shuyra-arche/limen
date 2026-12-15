//! Admission inputs for the local control ABI. The selected image owns all native decisions.
use super::format::Format;
pub use super::{context::Controls, format::Format as Profile};
use crate::{
    memory::mmu::{
        internal::control::Domain,
        treaty::{Context, LocalContext, SwitchError},
    },
    model::PhysicalAddress,
};

pub type Predecessor = core::convert::Infallible;
pub type Preparation = PhysicalAddress;
pub struct Admission {
    pub user_branches: bool,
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
