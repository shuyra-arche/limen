#![allow(dead_code)]
use crate::basis::nest::projection::{Projection, View};
fn raw<'a>(view: &'a mut View<'_>) -> &'a mut Projection { view.projection() }
