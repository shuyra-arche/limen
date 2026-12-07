//! Typed authorization record: common Node and immutable domain authority.

use super::{
    PendLocator,
    branch::{Ancestry, Node},
};

/// One typed authorization record. Its common node and domain authority are
/// constructed and reclaimed together in the original supplier's storage.
pub struct Pend<Permit> {
    pub(super) node: Node,
    pub(super) permit: Permit,
}

impl<Permit: Copy> Pend<Permit> {
    pub(super) fn new(locator: PendLocator, permit: &Permit, ancestry: Ancestry) -> Self {
        Self {
            node: Node::new(locator, ancestry),
            permit: *permit,
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/record.rs"]
mod tests;
