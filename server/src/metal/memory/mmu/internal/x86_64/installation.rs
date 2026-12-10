//! Local root installation and native translation maintenance.

use crate::metal::memory::mmu::internal::{
    InternalFormat, native_installation::NativeInstallation,
};

use super::{context::Controls, description::X86Mmu, format::Format};
use crate::metal::memory::mmu::treaty::{Context, LocalContext, SwitchError};
use crate::metal::processor::{
    description::x86_64::isa::{Cpuid, X86Extension, X86Isa},
    treaty::try_current_processor,
};
use core::arch::{asm, x86_64::__cpuid};
use limen_treaty::model::PhysicalAddress;

impl Controls {
    /// # Safety
    /// Execute with privileged CR and MSR access on the intended processor.
    pub unsafe fn current() -> Self {
        let (cr0, cr3, cr4): (usize, usize, usize);
        let (low, high): (u32, u32);
        unsafe {
            asm!("mov {}, cr0", "mov {}, cr3", "mov {}, cr4", out(reg) cr0, out(reg) cr3, out(reg) cr4, options(nostack, nomem));
            asm!("rdmsr", in("ecx") 0xc000_0080u32, out("eax") low, out("edx") high, options(nostack, nomem));
        }
        let efer = u64::from(high) << 32 | u64::from(low);
        let pat_supported = __cpuid(0).eax >= 1 && {
            let features = __cpuid(1);
            X86Isa::describe(Cpuid::LeafOne([features.ecx, features.edx])).has(X86Extension::Pat)
        };
        let pat = if pat_supported {
            let (low, high): (u32, u32);
            unsafe {
                asm!("rdmsr", in("ecx") 0x277u32, out("eax") low, out("edx") high,
                    options(nostack, nomem));
            }
            Some(u64::from(high) << 32 | u64::from(low))
        } else {
            None
        };
        Self {
            cr0,
            cr3,
            cr4,
            efer,
            pat,
        }
    }

    /// Check the executing CPU's physical address width and optional 1 GiB pages.
    fn local_format(self) -> Option<Format> {
        if self.pat.is_none() || __cpuid(0x8000_0000).eax < 0x8000_0008 {
            return None;
        }
        self.format(X86Mmu::describe(
            __cpuid(0x8000_0008).eax,
            __cpuid(0x8000_0001).edx,
        ))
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
        let flags: usize;
        unsafe { asm!("pushfq", "pop {}", out(reg) flags) };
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
        unsafe { asm!("mfence", options(nostack, preserves_flags)) };
    }

    unsafe fn synchronize_tree(&self) {
        unsafe {
            asm!(
                "mfence", "mov {root}, cr3", "mov cr3, {root}", "mfence",
                root = out(reg) _, options(nostack, preserves_flags)
            );
        }
    }

    unsafe fn synchronize_instructions(&self) {
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        let _ = __cpuid(0);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }

    unsafe fn synchronize_leaf(&self, address: limen_treaty::model::InternalAddress) {
        unsafe {
            asm!("mfence", "invlpg [{address}]", "mfence",
                address = in(reg) address.get(), options(nostack, preserves_flags));
        }
    }

    unsafe fn install(&self, next: Controls) {
        unsafe {
            asm!("mov cr3, {next}", next = in(reg) next.cr3, options(nostack, preserves_flags));
        }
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
