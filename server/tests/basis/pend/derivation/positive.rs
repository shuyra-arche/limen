#![allow(dead_code, unused_imports)]
use crate::{basis::{copy::Permit, pend::{self, HoldingAccess, HoldingSlot, PendPool, PreparedPosition, Derivation, RootRef, RootSupply}}, metal::sync::treaty::TurnAccess};
fn publish<'turn, F: FnOnce(&mut TurnAccess<'turn>, HoldingAccess<Permit>)>(
    pool: &'static PendPool<Permit>, proof: Derivation<'_, 'turn, Permit, F>,
    receiver: &'static HoldingSlot<Permit>,
) { let _ = proof.commit(pool, receiver); }
