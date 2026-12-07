#![allow(dead_code)]
use crate::{
    basis::{copy::Permit, derivation::Derivation, pend::{PendPool, PreparedPosition}},
};

fn publish(pool: &'static PendPool<Permit>, proof: Derivation<'_, '_, Permit>, receiver: PreparedPosition) {
    let _ = pool.derive(proof, receiver);
}
