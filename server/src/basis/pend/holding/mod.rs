//! Linear installed holdings and their exact receive positions.
use super::{
    branch::{AUTHORITY_TURNS, CHAIN_TURNS},
    reference::PendRef,
};

mod access;
mod position;

pub(crate) use access::DeliveryMode;
pub use access::HoldingAccess;
pub(in crate::basis) use access::{ErasedHoldingRef, RootReceipt};
pub use position::HoldingSlot;
pub(crate) use position::PreparedPosition;
pub(in crate::basis) use position::{HoldingOwner, HoldingPosition, PositionRef, PositionSeal};

/// The holding position and authority chain, without allocating edge material.
pub(crate) const HOLDING_AUTHORITY_TURNS: usize = 1 + AUTHORITY_TURNS;
/// The holding path and the edge supply needed for derivation or registration.
pub(crate) const HOLDING_TURNS: usize = 1 + CHAIN_TURNS;

/// One original stable Node pin per branch on the complete authority path.
pub(crate) const HOLDING_PINS: usize = super::branch::MAX_DEPTH;

/// Exactly one contribution to the original Pend's holding count. Moving it
/// between positions preserves that contribution. Only Pend may create it
/// or end its contribution under the original ledger's Turn.
pub(in crate::basis) struct HeldPend(pub(super) PendRef);

impl HeldPend {
    pub(in crate::basis) fn has_permit<Permit: 'static>(&self) -> bool {
        self.0.locator().has_permit::<Permit>()
    }
}
