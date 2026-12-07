#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(pool: &'static PendPool<Permit>, held: &mut TurnAccess<'_>, receiver: PreparedPosition, permit: Permit, root: RootRef) {
    let _ = pool.issue_root(held, receiver, permit, root);
}
