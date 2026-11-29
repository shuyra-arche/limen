//! RISC-V CPU descriptions keep hardware IDs in their original tree scope.

use super::super::cpu::Scope;
use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node};

const HART_LIMIT: usize = 256;

/// Locate RISC-V Hart descriptions within the source tree's `/cpus` scope.
pub struct RiscvCpus<'a> {
    tree: DeviceTree<'a>,
    scope: Scope<'a>,
}

impl<'a> RiscvCpus<'a> {
    pub fn new(tree: DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let Some(scope) = Scope::read(&tree)? else {
            return Ok(None);
        };
        Ok(Some(Self { tree, scope }))
    }

    pub fn node(&self) -> Node<'_, 'a> {
        self.scope.node(&self.tree).expect("original CPU node")
    }

    /// Resolve a CPU interrupt-controller phandle in the original CPU scope.
    /// A physical Hart ID is not a controller's dense target index.
    pub(crate) fn interrupt_hart(&self, handle: u32) -> Result<u64, Error> {
        let node = self.tree.phandle(handle)?.ok_or(Error::Missing)?;
        if !node.compatible(b"riscv,cpu-intc")?
            || node.property(b"interrupt-controller")? != Some(b"")
            || node.property(b"#interrupt-cells")? != Some(&1u32.to_be_bytes())
        {
            return Err(Error::Unsupported);
        }
        let parent = node.parent()?.ok_or(Error::Missing)?;
        let candidate = self.scope.candidate(&parent)?.ok_or(Error::Format)?;
        let id = candidate.id;
        if self
            .cpu(id)?
            .is_none_or(|cpu| cpu.node().id() != parent.id())
        {
            return Err(Error::Conflict);
        }
        Ok(id)
    }

    /// Check the complete homogeneous interrupts-extended list. The returned
    /// index follows controller wiring rather than the physical Hart number.
    pub(crate) fn interrupt_index(
        &self,
        bytes: &[u8],
        cause: u32,
        hart: u64,
    ) -> Result<Option<(usize, usize)>, Error> {
        let (pairs, remainder) = bytes.as_chunks::<8>();
        let count = pairs.len();
        if count == 0 || !remainder.is_empty() {
            return Err(Error::Format);
        }
        if count > HART_LIMIT {
            return Err(Error::Capacity);
        }
        let mut seen = [0; HART_LIMIT];
        let mut target = None;
        for (index, pair) in pairs.iter().enumerate() {
            let handle = u32::from_be_bytes(pair[..4].try_into().unwrap());
            let kind = u32::from_be_bytes(pair[4..].try_into().unwrap());
            if kind != cause {
                return Err(Error::Unsupported);
            }
            let id = self.interrupt_hart(handle)?;
            if seen[..index].contains(&id) {
                return Err(Error::Conflict);
            }
            seen[index] = id;
            if id == hart {
                target = Some((index, count));
            }
        }
        Ok(target)
    }

    /// Locate a Hart by hardware ID. Validate the whole CPU identity scope
    /// before returning so duplicate or malformed siblings cannot be missed.
    pub fn cpu(&self, hart: u64) -> Result<Option<RiscvCpu<'_, 'a>>, Error> {
        let mut found = None;
        self.scope.scan::<HART_LIMIT>(&self.tree, |node, entry| {
            if entry.id == hart {
                found = Some(RiscvCpu {
                    node: *node,
                    id: entry.id,
                    enabled: entry.enabled,
                });
            }
            Ok(())
        })?;
        Ok(found)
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
