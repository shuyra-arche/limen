//! The original Server arrival after the Image's native stack switch.

use crate::metal::platform::boot::{admission, treaty::MajorMaterial};
use crate::metal::platform::firmware::uefi::Loader;
use crate::metal::processor::execution::x86_64::terminal;

/// Transfer to the major stack and install the early diagnostic IDT.
///
/// # Safety
/// Call once, after ExitBootServices, on the sole boot CPU in ring zero.
/// Keep the original loader, mappings, GDT, stack and image live through admission.
pub unsafe fn major(
    processor: usize,
    input: &Loader<'_>,
    stack_top: usize,
    material: &'static MajorMaterial,
) -> ! {
    unsafe {
        (super::startup().major)(
            processor,
            core::ptr::from_ref(input).cast(),
            stack_top,
            core::ptr::from_ref(material).cast(),
            arrive,
        )
    }
}

unsafe extern "sysv64" fn arrive(
    processor: usize,
    input: *const (),
    stack_top: usize,
    material: *const (),
) -> ! {
    unsafe { super::local::clear_local() };
    unsafe { terminal::initialize() };
    unsafe {
        admission::start(
            processor,
            input,
            stack_top,
            &*material.cast::<MajorMaterial>(),
        )
    }
}
