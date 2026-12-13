//! Retained byte access, register windows and command completion.
//!
//! Image publication providers are selected through [`super::assembly`].

pub use crate::memory::command;
pub mod ram;
pub mod register;
