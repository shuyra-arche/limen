//! Exact offers, independent consent positions and grouped receipt settlement.
use crate::utils::identity::treaty::Generation;

mod issuer;
mod publication;
mod receiver;

pub use issuer::{Issuer, Offer, OfferSlot};
pub(in crate::basis) use publication::{PreparedIssue, ReceiveSeal};
pub use receiver::{Consent, ConsentSlot, Holding, Receiver, Reference, Revoker};

/// Finite policy bound for one atomic group. The caller supplies the actual
/// Turn capacity for every receiver, issuer, and resource participant.
pub const MAX_RECEIVERS: usize = 10;

/// One founding receipt joins its receiving position, original Node, Origin,
/// and the edge supply used by registered effects. A root has no ancestors.
pub(crate) const RECEIPT_TURNS: usize = 4;
pub(crate) const RECEIPT_PINS: usize = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IssueId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Terms<Source, Permit> {
    source: Source,
    permit: Permit,
}

#[cfg(test)]
#[path = "../../../../../tests/basis/cage/consent.rs"]
mod tests;
