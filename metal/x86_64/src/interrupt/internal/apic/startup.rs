//! Original xAPIC INIT/SIPI transaction and exclusive trampoline.
use super::{Failure, LocalApic};
use metal::{model::PhysicalAddress, processor::treaty::StartError};
/// The caller owns the low executable page and a timer valid after firmware exit.
/// The delay takes microseconds and reports whether the full interval elapsed.
pub enum Startup {
    Xapic {
        controller: LocalApic<'static>,
        trampoline: core::ptr::NonNull<[core::mem::MaybeUninit<u8>; 4096]>,
        delay: fn(u32) -> bool,
    },
}
fn failure(error: Failure) -> StartError {
    match error {
        Failure::Scope => StartError::Rejected(-2),
        Failure::Busy => StartError::Rejected(-1),
        Failure::Unconfirmed => StartError::Unconfirmed(-1),
    }
}

// Preflight is held while the original reset page is written and published.
unsafe impl metal::processor::treaty::Startup for Startup {
    unsafe fn wake(
        &mut self,
        processor: usize,
        publish: impl FnOnce(
            core::ptr::NonNull<[core::mem::MaybeUninit<u8>; 4096]>,
        ) -> Result<(), StartError>,
    ) -> Result<(), StartError> {
        let Self::Xapic {
            controller,
            trampoline,
            delay,
        } = self;
        let page = PhysicalAddress::new(trampoline.addr().get() as u64);
        let prepared = controller.prepare(processor, page).map_err(failure)?;
        publish(*trampoline)?;
        unsafe { prepared.start(*delay) }.map_err(failure)
    }
}
