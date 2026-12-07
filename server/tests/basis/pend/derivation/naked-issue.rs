#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(supply: RootSupply<Permit>, held: &mut TurnAccess<'_>, root: RootRef, permit: Permit) {
    let _ = supply.issue(held, root, permit, (), |_, _| {});
}
