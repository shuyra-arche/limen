#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn publish(pool: &'static PendPool<Permit>, held: &mut TurnAccess<'_>, source: HoldingAccess<Permit>, receiver: PreparedPosition, narrowed: Permit) {
    let _ = pool.derive(source, held, receiver, narrowed);
}
