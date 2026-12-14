//! Describe and verify the exact PSCI conduit used by platform consumers.

pub use super::super::psci::{Conduit, Psci, PsciDescription, PsciError, PsciVersion};
use crate::description::treaty::devicetree::{Error, Node};

/// Interpret the original CPU node's firmware start method. This is only
/// a binding declaration, not proof of a live conduit or startup authority.
pub fn starts_with_psci(node: &Node<'_, '_>) -> Result<bool, Error> {
    Ok(node.property(b"enable-method")? == Some(b"psci\0"))
}
