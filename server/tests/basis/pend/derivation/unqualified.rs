#![allow(dead_code)]
use crate::{
    basis::{
        copy::Permit,
        derivation::Derivation,
        pend::HoldingAccess,
    },
    metal::sync::treaty::TurnAccess,
};

fn forge(held: &mut TurnAccess<'_>, source: HoldingAccess<Permit>, narrowed: Permit) {
    let _ = Derivation::new(held, source, narrowed, ());
}
