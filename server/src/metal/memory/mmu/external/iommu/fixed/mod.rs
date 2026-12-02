//! Native rootless protection of an entire controlled PCI group.

mod group;
mod selection;

pub use group::{Grant, Group, Member, Progress};
