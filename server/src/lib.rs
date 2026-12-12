#![no_std]

// Native guests supply the owner-local fixtures in their own crate root.
macro_rules! native_fixture {
    ($module:item) => {};
}

pub mod allocator;
pub mod basis;
pub mod cross;
pub mod entry;
pub(crate) mod identity;
pub(crate) mod index;
pub mod sync;

#[cfg(test)]
extern crate std;
