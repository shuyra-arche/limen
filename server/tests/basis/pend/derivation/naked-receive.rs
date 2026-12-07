#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge<'turn, F: FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>)>(
    pool: &'static PendPool<Permit>, proof: Derivation<'_, 'turn, Permit, F>, receiver: PreparedPosition,
) {
    let _ = proof.commit_receive::<HoldingAccess<Permit>, pend::Error>(pool, |_| Ok(receiver), |_, h| h, ());
}
