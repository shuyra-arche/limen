//! Publish the original Server launch and deliver its native wake.

use crate::processor::entry::arm::{MinorLayout, MinorRegisters};
use core::{
    cell::UnsafeCell,
    mem::{MaybeUninit, offset_of},
    ptr::from_ref,
};

use crate::{
    firmware::treaty::psci::Psci,
    processor::{
        execution::backend::terminal::vectors,
        executor::startup::minor::{self as launch, LaunchRecord, StartError},
    },
};

#[derive(Clone, Copy)]
pub enum Startup {
    Psci(Psci),
}

pub type DeliveryError = core::convert::Infallible;
pub(in crate::processor::executor) type MinorContext = UnsafeCell<MaybeUninit<MinorRegisters>>;

pub(in crate::processor::executor) const fn minor_context() -> MinorContext {
    UnsafeCell::new(MaybeUninit::uninit())
}

#[doc(hidden)]
pub struct LaunchLayout;

// The entering processor claims the state word published by LaunchRecord.
// These offsets describe that record and its embedded launch input.
unsafe impl MinorLayout for LaunchLayout {
    const STATE: usize = launch::STATE_OFFSET;
    const PROCESSOR: usize = launch::PROCESSOR_OFFSET;
    const STACK: usize = launch::STACK_OFFSET;
    const REGISTERS: usize = offset_of!(LaunchRecord, context);
    const PUBLISHED: u32 = launch::PUBLISHED;
    const ENTERED: u32 = launch::ENTERED;
}

pub(in crate::processor::executor) unsafe fn wake_minor(
    slot: &LaunchRecord,
    processor: usize,
    Startup::Psci(service): &mut Startup,
) -> Result<(), StartError> {
    let startup = super::startup();
    let registers = unsafe { (startup.capture)(vectors(), arrive) };
    unsafe { (*slot.context.get()).write(registers) };
    slot.publish();
    let ptr = from_ref(slot);
    // The target begins with translation off and reads this same publication.
    unsafe { (startup.clean_launch)(ptr.cast(), size_of::<LaunchRecord>()) };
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
    launch::arrive(processor, unsafe { &*slot.cast::<LaunchRecord>() })
}
