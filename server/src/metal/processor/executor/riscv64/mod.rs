pub(in crate::metal) mod entry;
pub(in crate::metal::processor) mod local;
pub(in crate::metal) use local::current_delivery;
#[cfg(limen_firmware = "sbi")]
mod major;
pub(super) mod minor;
pub(in crate::metal::processor) mod protection;
