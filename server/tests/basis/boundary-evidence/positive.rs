#![allow(dead_code)]
use crate::basis::{nest::{ProjectionPhase, projection::{Projection, View}}, unit::{FundedWaitOutcome, FundedWaitReply}};
fn observe<'a>(view: &'a View<'_>) -> &'a Projection { view.projection() }
fn finish_install(view: &mut View<'_>) { if view.projection().phase() == ProjectionPhase::Installing { view.activate(); } }
fn take(reply: &FundedWaitReply) -> Option<FundedWaitOutcome> { reply.take() }
