//! Legacy xAPIC startup. The loader reserves one executable SIPI page
//! below 1 MiB. Its contents and the BSP's identity mappings stay resident.
use crate::metal::processor::{
    description::x86_64::descriptor::Descriptor,
    executor::{
        local,
        startup::minor::{self as launch, Minor, StartError},
        x86_64::entry as machine,
    },
};
use crate::metal::{
    interrupt::x86_64::internal::apic::{Failure, LocalApic},
    memory::mmu::internal::x86_64::context::Controls,
    processor::execution::x86_64::terminal,
};
use core::{ptr, sync::atomic::Ordering};
use limen_treaty::model::PhysicalAddress;
use metal::processor::entry::x86_64::{
    MinorLayout, ResetParameters, Startup as NativeStartup, StartupSet,
};

use super::startup;

/// The original GDT and selector observed before any Runtime replacement.
/// The trusted startup owner keeps the original mapping live for later SIPIs.
#[derive(Clone, Copy)]
pub(super) struct Launch {
    gdt: Descriptor,
    code: u16,
}

impl Launch {
    pub(super) fn observe() -> Self {
        Self {
            gdt: machine::current_gdt(),
            code: machine::current_code(),
        }
    }
}

pub type DeliveryError = isize;

pub(in crate::metal::processor::executor) struct MinorContext;
pub(in crate::metal::processor::executor) const fn minor_context() -> MinorContext {
    MinorContext
}

/// The caller owns the low executable page and a timer valid after firmware exit.
/// The delay takes microseconds and reports whether the full interval elapsed.
pub enum Startup {
    Xapic {
        controller: LocalApic<'static>,
        trampoline: core::ptr::NonNull<[core::mem::MaybeUninit<u8>; 4096]>,
        delay: fn(u32) -> bool,
    },
}
#[doc(hidden)]
pub struct Layout;

unsafe impl MinorLayout for Layout {
    const STATE: usize = launch::STATE_OFFSET;
    const PROCESSOR: usize = launch::PROCESSOR_OFFSET;
    const STACK: usize = launch::STACK_OFFSET;
    const PUBLISHED: u32 = launch::PUBLISHED;
    const ENTERED: u32 = launch::ENTERED;
}

#[doc(hidden)]
pub const fn configure<S: NativeStartup<Layout>>() -> StartupSet {
    StartupSet::new::<Layout, S>(finish)
}

fn failure(error: Failure) -> StartError {
    match error {
        Failure::Scope => StartError::Rejected(-2),
        Failure::Busy => StartError::Rejected(-1),
        Failure::Unconfirmed => StartError::Unconfirmed(-1),
    }
}

pub(in crate::metal::processor::executor) unsafe fn wake_minor(
    slot: &Minor,
    processor: usize,
    method: &mut Startup,
) -> Result<(), StartError> {
    let Startup::Xapic {
        controller,
        trampoline,
        delay,
    } = method;
    let page = PhysicalAddress::new(trampoline.addr().get() as u64);
    // Reject conflicting or uncertain old ICR effects before rewriting
    // the original trampoline.
    let prepared = controller.prepare(processor, page).map_err(failure)?;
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
        cr3: low(controls.cr3)?,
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
    // The original caller keeps the trampoline and qualified APIC alive.
    // Identity mapping of the trampoline is this boot profile's premise.
    unsafe { prepared.start(*delay) }.map_err(failure)
}

unsafe extern "sysv64" fn finish(processor: usize, slot: *const ()) -> ! {
    unsafe { super::local::clear_local() };
    // The major CPU has already published the complete, immutable diagnostic IDT.
    terminal::load_idt();
    assert!(super::entry::matches_identity(processor));
    // The native prefix has acquired and claimed the original descriptor.
    launch::arrive(processor, unsafe { &*slot.cast::<Minor>() })
}
