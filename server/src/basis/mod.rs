pub mod cage;
pub mod care;
pub mod cell;
pub mod copy;
pub(crate) mod correspondence;
pub mod flat;
pub mod hold;
pub mod mapping;
// The Pager shares the address owner's Turn and private local identities.
pub use mapping::pager;
pub mod material;
pub mod nest;
pub mod pend;
mod qualification;
pub mod room;
pub mod sign;
pub mod unit;

/// Completion of the caller's original retirement step. Pending retains
/// the owner's obligations. Retired says nothing about other owners,
/// native receipts, or a later occupant at the same address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retirement {
    Pending,
    Retired,
}
