//! Native extension preservation at a trusted machine boundary.
//!
//! This is an internal hardware contract, not a public Unit ABI or an
//! admission to execute an extension in an ordinary Rust continuation.

pub(crate) use crate::metal::processor::execution::extension::ClaimError;
pub(crate) use crate::metal::processor::execution::extension::Lease;
pub use crate::metal::processor::execution::extension::Supply;

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use crate::metal::processor::execution::riscv64::extension::{
    Body, Component, Floating, Image, Pause, Segment,
};

pub use metal::processor::execution::riscv64::extension::Preservation;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use metal::processor::execution::riscv64::extension::{Install, Preserve};

/// A bounded native segment and its independently supplied material.
///
/// # Safety
/// The segment is tied to its qualified processors and exclusive material.
/// Reset establishes all defined initial values, without hardware access.
/// Run starts and returns in the ordinary profile; every pause happens only
/// after preservation and access closure of ALL admitted groups. Before
/// returning into the body, restore its exact snapshots. No ordinary error
/// may abandon live state or leave an unclosed component. The body keeps
/// interrupts masked except in its explicitly admitted recoverable span;
/// it cannot unwind. An admitted migration is possible only after fully
/// closing the original processor's Window. The native capture must settle
/// all resident groups before ordinary handlers. Only a separately authorized
/// terminal return may discard the old stack after this settlement.
#[cfg_attr(
    not(limen_target),
    expect(
        dead_code,
        reason = "only native segment execution invokes these operations"
    )
)]
pub(in crate::metal::processor) unsafe trait NativeSegment:
    Send
{
    fn reset(&mut self);

    /// # Safety
    /// The caller owns the exact current occupancy, and the segment remains
    /// live and exclusive through every pause. None rejects before native
    /// entry; a partial/uncertain effect may not return here.
    unsafe fn run(&mut self, pause: &mut dyn FnMut()) -> Option<usize>;
}
