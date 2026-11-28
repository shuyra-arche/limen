use crate::metal::{
    platform::boot::handoff::{Descriptions, Facts, uefi},
    processor::executor::aarch64::native,
};

pub(crate) unsafe fn admit<'a>(
    processor: usize,
    input: *const (),
    descriptions: &mut Descriptions<'a>,
) -> Option<Facts<'a>> {
    unsafe { uefi::admit(processor, native::boot_identity(), input, descriptions) }
}
