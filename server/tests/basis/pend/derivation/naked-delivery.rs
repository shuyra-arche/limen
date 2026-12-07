#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn forge(held: &mut TurnAccess<'_>, source: HoldingAccess<Permit>, receiver: PreparedPosition) {
    let _ = source.deliver_to(held, receiver, pend::DeliveryMode::Transfer);
}
