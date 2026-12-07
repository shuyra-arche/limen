#![allow(dead_code)]
use crate::basis::nest::{ProjectionId, State};
fn raw(state: &mut State, id: ProjectionId) { let _ = state.original_view(id); }
