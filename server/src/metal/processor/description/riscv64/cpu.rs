//! RISC-V CPU descriptions keep hardware IDs in their original tree scope.

use super::super::cpu::Scope;
use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node, NodeId};

const HART_LIMIT: usize = 256;

/// The validated CPU identity declarations of the original device tree.
pub struct RiscvCpus<'a> {
    scope: Scope<'a>,
}

impl<'a> RiscvCpus<'a> {
    pub fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        Ok(Scope::read::<HART_LIMIT>(tree, |_, _| Ok(()))?.map(|scope| Self { scope }))
    }

    pub fn source(&self) -> NodeId<'a> {
        self.scope.source()
    }

    /// Locate a CPU by its original physical Hart ID.
    pub fn cpu(&self, hart: u64) -> Option<RiscvCpu<'_, 'a>> {
        let (node, entry) = self.scope.find(hart)?;
        Some(RiscvCpu {
            node,
            id: entry.id,
            enabled: entry.enabled,
        })
    }

    /// Interpret a direct CPU child in the already validated original scope.
    /// Its consumers interpret their own relationships to that identity.
    pub(in crate::metal) fn identify(&self, node: &Node<'_, 'a>) -> Option<u64> {
        self.scope.candidate(node).map(|entry| entry.id)
    }
}

/// One described Hart, with a locator in the original device tree.
pub struct RiscvCpu<'tree, 'a> {
    node: Node<'tree, 'a>,
    id: u64,
    enabled: bool,
}

impl<'tree, 'a> RiscvCpu<'tree, 'a> {
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the description permits use. The hardware still confirms entry.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn node(&self) -> &Node<'tree, 'a> {
        &self.node
    }
}
