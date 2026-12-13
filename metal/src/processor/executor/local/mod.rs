//! Consumer storage and native Executor binding.
use core::any::Any;
pub(crate) mod stack;

/// Consumer storage installed once with the trusted local machine record.
///
/// # Safety
/// Storage may be shared by address for startup. Only its designated CPU
/// may bind it or access the resulting processor-local record. Implementors
/// must retain its actual storage and identity for the whole installation.
pub unsafe trait LocalSupply: 'static {
    /// # Safety
    /// Called once by the entering CPU, before publication of the local address.
    unsafe fn bind(&'static self) -> &'static dyn Any;
}

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
mod resident;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use resident::*;

#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
pub enum Protection {}
#[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
impl Protection {
    pub fn participant<T: Any>(&self) -> Option<&'static T> {
        match *self {}
    }
    pub(in crate::processor) fn is_outer(&self) -> bool {
        match *self {}
    }
}
