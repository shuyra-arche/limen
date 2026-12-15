//! UEFI loader input and memory descriptor format.

mod loader;
pub(super) mod map;

pub use loader::{AcpiInput, DeviceTree, Loader};
