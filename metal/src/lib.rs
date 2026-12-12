#![no_std]

//! Independently usable machine contracts.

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
