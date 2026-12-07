#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge<'turn, F: FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>)>(proof: Derivation<'_, 'turn, Permit, F>) {
    let _ = proof.into_parts();
}
