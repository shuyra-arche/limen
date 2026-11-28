use crate::metal::{
    platform::boot::handoff::{Descriptions, Facts, uefi},
    processor::executor::aarch64::entry::boot_identity,
};

pub(crate) unsafe fn admit<'a>(
    processor: usize,
    input: *const (),
    descriptions: &mut Descriptions<'a>,
) -> Option<Facts<'a>> {
    unsafe { uefi::admit(processor, boot_identity(), input, descriptions) }
}
