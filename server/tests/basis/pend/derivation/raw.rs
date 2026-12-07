#![allow(dead_code)]
use crate::{
    basis::{
        copy::Permit,
        pend::{HoldingAccess, PendPool, PreparedPosition},
    },
    metal::sync::treaty::TurnAccess,
};

fn publish(pool: &'static PendPool<Permit>, held: &mut TurnAccess<'_>, source: HoldingAccess<Permit>, receiver: PreparedPosition, narrowed: Permit) {
    let _ = pool.derive(source, held, receiver, narrowed);
}
