#![no_std]

//! Independently usable machine contracts.

macro_rules! native_fixture {
    ($module:item) => {
        #[cfg(all(
            any(limen_image = "elf", limen_image = "pecoff"),
            feature = "native-fixtures"
        ))]
        $module
    };
}

pub mod chrono;
pub mod firmware;
pub mod interrupt;
pub mod memory;
pub mod processor;

pub mod description;
pub mod model;
pub mod module;
pub mod pci;
#[cfg(test)]
extern crate std;

pub mod boot;
