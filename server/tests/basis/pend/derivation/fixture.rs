#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(held: &mut TurnAccess<'_>, source: HoldingAccess<Permit>, narrowed: Permit) {
    let _ = Derivation::fixture(held, source, narrowed, |_, _| {});
}
