//! Publish the original Server launch and deliver its native wake.

use core::{
    cell::UnsafeCell,
    mem::{MaybeUninit, offset_of},
    ptr::from_ref,
};
use metal::processor::entry::arm::{MinorLayout, MinorRegisters};

use crate::metal::{
    platform::firmware::treaty::psci::Psci,
    processor::{
        execution::aarch64::terminal::vectors,
        executor::startup::minor::{self as launch, Minor, StartError},
    },
};

#[derive(Clone, Copy)]
pub enum Startup {
    Psci(Psci),
}

pub type DeliveryError = core::convert::Infallible;
pub(in crate::metal::processor::executor) type MinorContext =
    UnsafeCell<MaybeUninit<MinorRegisters>>;

pub(in crate::metal::processor::executor) const fn minor_context() -> MinorContext {
    UnsafeCell::new(MaybeUninit::uninit())
}

#[doc(hidden)]
pub struct LaunchLayout;

// Each offset names its original Server field. The Server owns and releases
// the same state word that the starting PE acquires and exclusively claims.
unsafe impl MinorLayout for LaunchLayout {
    const STATE: usize = launch::STATE_OFFSET;
    const PROCESSOR: usize = launch::PROCESSOR_OFFSET;
    const STACK: usize = launch::STACK_OFFSET;
    const REGISTERS: usize = offset_of!(Minor, context);
    const PUBLISHED: u32 = launch::PUBLISHED;
    const ENTERED: u32 = launch::ENTERED;
}

pub(in crate::metal::processor::executor) unsafe fn wake_minor(
    slot: &Minor,
    processor: usize,
    Startup::Psci(service): &mut Startup,
) -> Result<(), StartError> {
    let startup = super::startup();
    let registers = unsafe { (startup.capture)(vectors(), arrive) };
    unsafe { (*slot.context.get()).write(registers) };
    slot.publish();
    let ptr = from_ref(slot);
    // The target begins with translation off and reads this same publication.
    unsafe { (startup.clean_launch)(ptr.cast(), size_of::<Minor>()) };
    unsafe {
        service.cpu_on(
            processor,
            startup.minor as *const (),
            ptr.expose_provenance(),
        )
    }
    .map_err(StartError::Rejected)
}

unsafe extern "C" fn arrive(processor: usize, slot: *const ()) -> ! {
    assert!(super::entry::matches_identity(processor));
    launch::arrive(processor, unsafe { &*slot.cast::<Minor>() })
}
