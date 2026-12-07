#![allow(dead_code)]
use crate::basis::unit::{FundedWaitOutcome, FundedWaitReply};
fn raw(reply: &FundedWaitReply) { reply.publish(FundedWaitOutcome::Capacity); }
