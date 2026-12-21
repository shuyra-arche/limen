//! Retained byte access, register windows and command completion.
//!
//! Image publication providers are selected through [`super::assembly`].

/// Permitted direction through a fixed inbound window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    ReadMemory,
    WriteMemory,
}
pub mod ram;
pub mod register;

/// Independent control of the last possible access by one physical source.
///
/// # Safety
/// Retain the original device, clocks, register and fabric controls. True
/// proves that no further access can start under this opening and all prior
/// reads, writes, caches and fabric effects have settled, even if the issuer
/// disappeared or enable failed. Never trust a caller's completion report.
/// A device with a delegated doorbell must first exclude new writes to it.
/// Return false when uncertain. Each poll must be bounded and nonblocking.
pub unsafe trait Drain: core::any::Any {
    fn drained(&mut self) -> bool;
}
