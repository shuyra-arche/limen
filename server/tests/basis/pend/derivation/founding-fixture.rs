#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(held: &mut TurnAccess<'_>, root: RootRef) {
    root.fixture_found::<Permit, ()>(held, 1, |_, _| ());
}
