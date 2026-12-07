#![allow(dead_code)]
use crate::basis::{copy::Permit, derivation::Seal};
struct Forged;
impl Seal<Permit> for Forged {}
