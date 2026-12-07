#![allow(dead_code)]
use crate::basis::nest::projection::{Projection, View};
fn escape(view: &View<'_>) -> &'static Projection { view.projection() }
