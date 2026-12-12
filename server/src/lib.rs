#![no_std]

// Native guests supply the owner-local fixtures in their own crate root.
macro_rules! native_fixture {
    ($module:item) => {};
}

pub mod basis;
pub mod cross;
pub mod entry;
#[cfg(limen_target)]
pub mod units;
pub mod utils;

#[cfg(test)]
extern crate std;
