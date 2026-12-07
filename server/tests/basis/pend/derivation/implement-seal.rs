#![allow(dead_code)]
use crate::basis::{copy::Permit, qualification::Seal};
struct Forged;
impl Seal<Permit> for Forged {}
