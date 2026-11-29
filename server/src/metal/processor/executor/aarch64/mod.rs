pub(in crate::metal) mod entry;
pub(in crate::metal::processor) mod local;
#[cfg(limen_firmware = "uefi")]
pub(super) mod major;
pub(super) mod minor;
pub(in crate::metal::processor) mod protection;
