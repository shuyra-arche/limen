//! Processor contracts independent of the kernel and of particular backends.

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub mod assembly;
pub mod entry;
pub mod execution;
pub mod local;
mod protection;

pub use protection::{Idle, LocalProtection, Masking, Protection, ProtectionSource};

/// Hardware identity of a logical processor in its original scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessorId(usize);

impl ProcessorId {
    pub const fn new(value: usize) -> Self {
        Self(value)
    }

    pub const fn get(self) -> usize {
        self.0
    }
}

pub mod description;
pub(crate) mod executor;
pub mod treaty;
