use crate::processor::entry::riscv64::{MinorLayout, Startup as NativeStartup, StartupSet};

use crate::firmware::treaty::sbi::HartService;
use crate::processor::executor::startup::minor::{self as launch, LaunchRecord, StartError};

unsafe extern "Rust" {
    static LIMEN_RISCV_STARTUP: StartupSet;
}

pub(super) fn startup() -> &'static StartupSet {
    unsafe { &LIMEN_RISCV_STARTUP }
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
    StartupSet::new::<Layout, S>(arrive)
}

unsafe extern "C" fn arrive(hart: usize, slot: *const ()) -> ! {
    // The selected native entry has acquired and claimed this descriptor.
    launch::arrive(hart, unsafe { &*slot.cast::<LaunchRecord>() })
}

pub(in crate::processor::executor) fn root() -> Option<usize> {
    let context = crate::memory::mmu::internal::riscv64::context::Context::current()?;
    context.root()?;
    Some(context.bits() as usize)
}

pub enum Startup {
    Sbi(HartService),
}
pub type DeliveryError = core::convert::Infallible;

pub(in crate::processor::executor) struct MinorContext;
pub(in crate::processor::executor) const fn minor_context() -> MinorContext {
    MinorContext
}

pub(in crate::processor::executor) unsafe fn wake_minor(
    slot: &LaunchRecord,
    hart: usize,
    Startup::Sbi(service): &mut Startup,
) -> Result<(), StartError> {
    slot.publish();
    service
        .start(
            hart,
            startup().minor() as *const () as usize,
            core::ptr::from_ref(slot).expose_provenance(),
        )
        .map_err(StartError::Rejected)
}
