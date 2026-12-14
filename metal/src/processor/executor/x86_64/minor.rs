//! Legacy xAPIC startup. The loader reserves one executable SIPI page
//! below 1 MiB. Its contents and the BSP's identity mappings stay resident.

use crate::processor::entry::x86_64::{
    MinorLayout, ResetParameters, Startup as NativeStartup, StartupSet,
};
use crate::processor::{
    entry::x86_64::Descriptor,
    executor::{
        backend::entry as machine,
        local,
        startup::minor::{self as launch, LaunchRecord, StartError},
    },
};
use crate::{
    memory::mmu::internal::x86_64::context::Controls, processor::execution::backend::terminal,
};
use core::{ptr, sync::atomic::Ordering};

use super::startup;

/// The original GDT and selector observed before any Runtime replacement.
/// The trusted startup owner keeps the original mapping live for later SIPIs.
#[derive(Clone, Copy)]
pub(super) struct Launch {
    gdt: Descriptor,
    bridge: usize,
    code: u16,
}

impl Launch {
    pub(super) fn observe() -> Self {
        Self {
            gdt: machine::current_gdt(),
            bridge: unsafe { Controls::current() }.cr3,
            code: machine::current_code(),
        }
    }
}

pub type DeliveryError = isize;
pub(in crate::processor::executor) fn root() -> Option<usize> {
    let controls = unsafe { Controls::current() };
    (controls.four_level_untagged() && controls.cr3 != 0).then_some(controls.cr3)
}

pub(in crate::processor::executor) struct MinorContext;
pub(in crate::processor::executor) const fn minor_context() -> MinorContext {
    MinorContext
}

/// Exclusive control of the actual startup transaction.
///
/// # Safety
/// Reject conflicting ICR effects before calling `publish`. Start only
/// after it has succeeded, using its original executable page. Report
/// every possibly issued startup as unconfirmed until actually settled.
pub unsafe trait Startup {
    /// # Safety
    /// Retain the actual trampoline and delay authority through wakeup.
    unsafe fn wake(
        &mut self,
        processor: usize,
        publish: impl FnOnce(
            core::ptr::NonNull<[core::mem::MaybeUninit<u8>; 4096]>,
        ) -> Result<(), StartError>,
    ) -> Result<(), StartError>;
}
#[doc(hidden)]
pub struct Layout;

unsafe impl MinorLayout for Layout {
    const STATE: usize = launch::STATE_OFFSET;
    const PROCESSOR: usize = launch::PROCESSOR_OFFSET;
    const STACK: usize = launch::STACK_OFFSET;
    const ROOT: usize = launch::ROOT_OFFSET;
    const PUBLISHED: u32 = launch::PUBLISHED;
    const ENTERED: u32 = launch::ENTERED;
}

#[doc(hidden)]
pub const fn configure<S: NativeStartup<Layout>>() -> StartupSet {
    StartupSet::new::<Layout, S>(finish)
}

pub(in crate::processor::executor) unsafe fn wake_minor(
    slot: &LaunchRecord,
    processor: usize,
    method: &mut impl Startup,
) -> Result<(), StartError> {
    let publish = |trampoline: core::ptr::NonNull<[core::mem::MaybeUninit<u8>; 4096]>| {
        let controls = unsafe { Controls::current() };
        let storage = local::ordinary_storage().ok_or(StartError::Rejected(-2))?;
        let original = storage.launch().ok_or(StartError::Rejected(-2))?;
        let (gdt, cs) = (original.gdt, original.code);
        let low = |v: usize| u32::try_from(v).map_err(|_| StartError::Rejected(-2));
        // The reset stub uses a 32-bit far pointer and four-level identity mappings.
        if !controls.four_level_untagged() {
            return Err(StartError::Rejected(-2));
        }
        let params = ResetParameters {
            gdt_limit: gdt.limit,
            gdt_base: low(gdt.base)?,
            // Preserve PAE, PGE, OSFXSR and OSXMMEXCPT for the first Rust frame.
            cr4: (controls.cr4 as u32) & 0x6a0,
            cr3: low(if slot.is_mapped() {
                original.bridge
            } else {
                controls.cr3
            })?,
            efer: (controls.efer as u32 & (1 << 11)) | (1 << 8),
            cr0: controls.cr0 as u32,
            slot: low(ptr::from_ref(slot).expose_provenance())?,
            destination: low(startup().minor as *const () as usize)?,
            selector: cs,
        };
        let target = trampoline.cast::<u8>().as_ptr();
        unsafe { (startup().prepare_reset)(target, params) };
        core::sync::atomic::fence(Ordering::SeqCst);
        slot.publish();
        Ok(())
    };
    unsafe { method.wake(processor, publish) }
}

unsafe extern "sysv64" fn finish(processor: usize, slot: *const ()) -> ! {
    unsafe { super::super::registers::chosen().install(0) };
    // The major CPU has already published the complete, immutable diagnostic IDT.
    terminal::load_idt();
    assert!(super::entry::matches_identity(processor));
    // The native prefix has acquired and claimed the original descriptor.
    launch::arrive(processor, unsafe { &*slot.cast::<LaunchRecord>() })
}
