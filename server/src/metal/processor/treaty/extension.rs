//! Native extension preservation at a trusted machine boundary.
//!
//! This is an internal hardware contract, not a public Unit ABI or an
//! admission to execute an extension in an ordinary Rust continuation.

pub use crate::metal::processor::execution::riscv64::extension::{Component, Floating};

/// One exact component group's preservation obligation. The native
/// initialized-snapshot path currently returns Retained or Required.
/// Zero is a rejected native operation, not a preservation outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Preservation {
    Absent = 1,
    Initial = 2,
    Retained = 3,
    Required = 4,
}

/// Register-level entry points for a trusted assembly caller.
/// The caller must not treat these as ordinary compiler ABI boundaries:
/// install changes the entire component including callee-saved registers,
/// and preserve disables the component. Neither operation can unwind.
/// The original component's live ownership and the buffer lifetime, layout
/// and writability remain with the caller. Only a successful preserve
/// settles that component; a return of zero leaves the original obligation.
pub type Install = unsafe extern "C" fn(*const u64, usize) -> usize;
pub type Preserve = unsafe extern "C" fn(*mut u64, usize) -> usize;
