//! Local root installation and native translation maintenance.

use crate::metal::memory::mmu::internal::{
    InternalFormat, native_installation::NativeInstallation,
};

use super::{context::Controls, description::X86Mmu, format::Format};
use crate::metal::memory::mmu::native_ops::{maintenance, root_register, x86_translation};
use crate::metal::memory::mmu::treaty::{Context, LocalContext, SwitchError};
use crate::metal::processor::treaty::try_current_processor;
use limen_treaty::model::PhysicalAddress;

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

    /// Check the executing CPU's physical address width and optional 1 GiB pages.
    fn local_format(self) -> Option<Format> {
        self.pat?;
        let features = (x86_translation().features)()?;
        self.format(X86Mmu::describe(features.address_size, features.extended))
    }
}

/// Bind this processor's four-level, untagged CR3 installation authority.
///
/// # Safety
/// The caller owns the local root registers and PAT exclusively, with
/// physical address modifiers excluded. Keep that ownership, effective
/// memory types and all affected table storage live through retirement.
pub unsafe fn admit_root(processor: usize) -> Result<(LocalContext<'static>, Format), SwitchError> {
    unsafe { admit(processor, false) }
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
    unsafe { admit(processor, true) }
}

unsafe fn admit(
    processor: usize,
    user_branches: bool,
) -> Result<(LocalContext<'static>, Format), SwitchError> {
    NativeRoot::check(processor)?;
    let initial = unsafe { Controls::current() };
    let format = Format {
        user_branches,
        ..initial.local_format().ok_or(SwitchError::Scope)?
    };
    Ok((
        LocalContext::bind(processor, NativeRoot { format }, initial),
        format,
    ))
}

pub(in crate::metal::memory::mmu) struct NativeRoot {
    format: Format,
}

impl NativeRoot {
    fn root(&self, controls: Controls) -> PhysicalAddress {
        PhysicalAddress::new(controls.cr3 as u64)
    }

    fn with_root(&self, controls: Controls, root: PhysicalAddress) -> Option<Controls> {
        (root.get().is_multiple_of(4096) && root.get() < 1 << self.format.physical_bits).then_some(
            Controls {
                cr3: root.get() as usize,
                ..controls
            },
        )
    }
}

unsafe impl NativeInstallation for NativeRoot {
    type Controls = Controls;
    type Profile = Format;
    type Preparation = PhysicalAddress;

    fn check(processor: usize) -> Result<(), SwitchError> {
        use crate::metal::processor::description::x86_64::status;
        let flags = (x86_translation().flags)();
        if !status::Flags::from_bits(flags).interrupts_masked()
            || try_current_processor().is_none_or(|here| here.get() != processor)
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }

    fn profile(&self) -> Format {
        self.format
    }

    unsafe fn observe() -> Result<Controls, SwitchError> {
        Ok(unsafe { Controls::current() })
    }

    fn physical_root(&self, controls: Controls) -> Option<PhysicalAddress> {
        Some(self.root(controls))
    }

    fn supports(&self, previous: Controls, requested: Controls) -> bool {
        self.with_root(previous, self.root(requested)) == Some(requested)
    }

    fn prepare(&self, previous: Controls, root: PhysicalAddress) -> Option<Controls> {
        self.with_root(previous, root)
    }

    fn prepare_table(
        &self,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        if table != InternalFormat::X86_64(self.format)
            || self.physical_root(previous) == Some(root)
        {
            return None;
        }
        self.prepare(previous, root)
    }

    unsafe fn order_table(&self) {
        unsafe { maintenance().order_table() };
    }

    unsafe fn synchronize_tree(&self) {
        unsafe { maintenance().synchronize_tree() };
    }

    unsafe fn synchronize_instructions(&self) {
        unsafe { maintenance().synchronize_instructions() };
    }

    unsafe fn synchronize_leaf(&self, address: limen_treaty::model::InternalAddress) {
        unsafe { maintenance().synchronize_leaf(address.get()) };
    }

    unsafe fn install(&self, next: Controls) {
        unsafe { root_register().install(next.cr3 as u64) };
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

    /// Observe one original PML4 entry through its retained identity view.
    /// The caller holds the real original subtree and its stable structure.
    pub(crate) unsafe fn original_branch(
        &self,
        original: core::ptr::NonNull<u64>,
        index: usize,
    ) -> Result<u64, SwitchError> {
        let (native, previous) = self.confirmed_native()?;
        if index >= 512 || original.as_ptr().addr() != previous.cr3 || previous.cr3 == 0 {
            return Err(SwitchError::Scope);
        }
        // A volatile scalar observation, not an exclusive byte reference:
        // hardware may update Accessed on the retained original root.
        let entry = unsafe { original.as_ptr().add(index).read_volatile() };
        const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
        if entry & ADDRESS == previous.cr3 as u64 {
            // Recursive roots are not independent retained subtrees.
            return Err(SwitchError::Scope);
        }
        native
            .profile()
            .inherited_branch(entry)
            .ok_or(SwitchError::Scope)
    }
}
