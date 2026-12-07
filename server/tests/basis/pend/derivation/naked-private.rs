#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(pool: &'static PendPool<Permit>, held: &mut TurnAccess<'_>, receiver: PreparedPosition, permit: Permit) {
    let _ = pool.issue_private_root(held, receiver, permit, ());
}
