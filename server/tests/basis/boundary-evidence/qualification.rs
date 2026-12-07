#![allow(dead_code)]
use crate::basis::nest::{Qualification, projection::Projection};
fn raw(p: &mut Projection, q: &'static Qualification) { p.qualification = q; }
