//! Native extension preservation at a trusted machine boundary.
//!
//! This is an internal hardware contract, not a public Unit ABI or an
//! admission to execute an extension in an ordinary Rust continuation.

use super::ProcessorId;

#[cfg(target_arch = "riscv64")]
pub use crate::metal::processor::execution::riscv64::extension::{
    Body, Component, Floating, Pause, Segment,
};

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
#[cfg(target_arch = "riscv64")]
pub type Install = unsafe extern "C" fn(*const u64, usize) -> usize;
#[cfg(target_arch = "riscv64")]
pub type Preserve = unsafe extern "C" fn(*mut u64, usize) -> usize;

/// A bounded native segment with independently supplied continuation material.
///
/// # Safety
/// The segment is tied to its qualified processor and original, exclusive
/// component material. It starts and returns in the ordinary integer/base
/// profile; it never calls Rust with incompatible live register state.
/// Each pause is called only after actual preservation and access closure,
/// and may return on the same processor in a new admitted occupancy. Before
/// returning into the native segment, install its exact original snapshot.
/// No ordinary error may abandon live state or leave an unclosed component.
/// The native span may not enable interrupts or unwind; asynchronous
/// preservation and migration are not admitted by this contract.
pub unsafe trait NativeSegment {
    fn processor(&self) -> ProcessorId;

    /// # Safety
    /// The caller owns the exact current execution relation. The segment
    /// and its material remain live and exclusive through every pause.
    /// `None` is a rejection before native entry, not a partial departure.
    unsafe fn run<P: FnMut(Preservation)>(
        &mut self,
        pause: P,
    ) -> Option<(usize, Preservation)>;
}
