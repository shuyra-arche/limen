//! RISC-V CPU descriptions keep hardware IDs in their original tree scope.

use super::super::cpu::{Cpu, Scope};
use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node, NodeId};

const HART_LIMIT: usize = 256;

/// The validated CPU identity declarations of the original device tree.
pub struct RiscvCpus<'a> {
    scope: Scope<'a>,
}

impl<'a> RiscvCpus<'a> {
    pub fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        Ok(Scope::read::<HART_LIMIT>(tree, |_| Ok(()))?.map(|scope| Self { scope }))
    }

    pub fn source(&self) -> NodeId<'a> {
        self.scope.source()
    }

    /// Locate a CPU by its original physical Hart ID.
    pub fn cpu(&self, hart: u64) -> Option<Cpu<Node<'_, 'a>>> {
        self.scope.find(hart)
    }

    pub fn candidates(&self) -> impl Iterator<Item = Cpu<Node<'_, 'a>>> + '_ {
        self.scope.candidates()
    }

    /// Interpret a direct CPU child in the already validated original scope.
    /// Its consumers interpret their own relationships to that identity.
    pub(in crate::metal) fn identify(&self, node: &Node<'_, 'a>) -> Option<u64> {
        self.scope.identify(node)
    }
}
