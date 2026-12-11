use crate::metal::platform::boot::{admission, treaty::MajorMaterial};
use crate::metal::platform::firmware::uefi::Loader;
use crate::metal::processor::execution::aarch64::terminal::vectors;
use core::ptr::from_ref;

/// Establish the major CPU stack and exception vectors before delivering Boot.
///
/// # Safety
/// Call once on the boot PE, in non-secure EL1 with the image addressable.
/// Other PEs must stay parked. The Loader and its immutable buffers must remain valid.
pub unsafe extern "C" fn major(
    processor: usize,
    input: &Loader<'_>,
    stack_top: usize,
    material: &'static MajorMaterial,
) -> ! {
    unsafe {
        (super::startup().major)(
            processor,
            from_ref(input).cast(),
            stack_top,
            from_ref(material).cast(),
            vectors(),
            arrive,
        )
    }
}

unsafe extern "C" fn arrive(
    processor: usize,
    input: *const (),
    stack_top: usize,
    material: *const (),
) -> ! {
    unsafe {
        admission::start(
            processor,
            input,
            stack_top,
            &*material.cast::<MajorMaterial>(),
        )
    }
}
