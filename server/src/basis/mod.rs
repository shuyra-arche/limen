pub mod cage;
pub mod care;
pub mod copy;
pub(crate) mod correspondence;
pub mod hold;
pub mod mapping;
pub mod material;
pub mod pend;
mod qualification;
pub mod room;
pub mod sign;
pub mod unit;

// Keep the constructors within their original issuer. The public
// coordinates remain usable without opening the underlying owner.
pub use hold::flat;
pub use mapping::{nest, pager};
pub use material::cell;

/// Completion of the caller's original retirement step. Pending retains
/// the owner's obligations. Retired says nothing about other owners,
/// native receipts, or a later occupant at the same address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retirement {
    Pending,
    Retired,
}
