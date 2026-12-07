#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(held: &mut TurnAccess<'_>, root: RootRef, holding: HoldingAccess<Permit>) {
    root.attach_initial(held, holding, 0);
}
