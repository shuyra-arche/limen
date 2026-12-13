//! Local root installation and native translation maintenance.

use crate::memory::mmu::internal::{InternalFormat, native_installation::NativeInstallation};

use super::{context::Controls, format::Format};
use crate::memory::mmu::native_ops::{maintenance, root_register, x86_translation};
use crate::memory::mmu::treaty::{Context, LocalContext, SwitchError};
use crate::model::PhysicalAddress;
use crate::processor::treaty::try_current_processor;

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
        (x86_translation().qualify)(self, features)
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

pub(in crate::memory::mmu) struct NativeRoot {
    format: Format,
}

impl NativeRoot {
    fn root(&self, controls: Controls) -> PhysicalAddress {
        (x86_translation().root)(controls)
    }
    fn with_root(&self, controls: Controls, root: PhysicalAddress) -> Option<Controls> {
        (x86_translation().with_root)(self.format, controls, root)
    }
}

unsafe impl NativeInstallation for NativeRoot {
    type Controls = Controls;
    type Profile = Format;
    type Preparation = PhysicalAddress;

    fn check(processor: usize) -> Result<(), SwitchError> {
        use crate::processor::description::x86_64::status;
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

    // CR4.DE and CR4.MCE are local to the receiving processor. Preserve
    // all remaining controls exactly when comparing a peer's target.
    fn local_flags(controls: Controls) -> u8 {
        (controls.cr4 & ((1 << 3) | (1 << 6))) as u8
    }
    fn with_local_flags(mut controls: Controls, flags: u8) -> Controls {
        controls.cr4 = (controls.cr4 & !((1 << 3) | (1 << 6))) | usize::from(flags);
        controls
    }

    /// Observe one original PML4 entry through its retained identity view.
    /// The caller holds the real original subtree and its stable structure.
    unsafe fn original_branch(
        &self,
        previous: Controls,
        table: InternalFormat,
        original: core::ptr::NonNull<u64>,
        index: usize,
    ) -> Result<u64, SwitchError> {
        if index >= 512 || original.as_ptr().addr() != previous.cr3 || previous.cr3 == 0 {
            return Err(SwitchError::Scope);
        }
        // A volatile scalar observation, not an exclusive byte reference:
        // hardware may update Accessed on the retained original root.
        let entry = unsafe { original.as_ptr().add(index).read_volatile() };
        let InternalFormat::X86_64(f) = table else {
            return Err(SwitchError::Scope);
        };
        if f.profile != self.profile() {
            return Err(SwitchError::Scope);
        }
        f.encoding
            .inherited(f.profile, PhysicalAddress::new(previous.cr3 as u64), entry)
            .ok_or(SwitchError::Scope)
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
        if !matches!(table,InternalFormat::X86_64(f) if f.profile==self.format)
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

    unsafe fn synchronize_leaf(&self, address: crate::model::InternalAddress) {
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
}

impl crate::memory::mmu::internal::user_buffer::UserBuffer for NativeRoot {}
