//! One physical GICv3 domain with its shared firmware identity.

use metal::description::devicetree::{DeviceTree, Error, Node, NodeId, cell};
use metal::model::PhysicalRange;

pub mod cpu_interface;
pub mod distributor;
pub mod reception;
pub mod redistributor;
pub mod sgi;

/// Checked windows of one physical GICv3 domain, including its distributor.
/// This description confers no register access or external routing authority.
#[derive(Clone, Copy, Debug)]
pub struct GicV3<'a> {
    source: NodeId<'a>,
    distributor: PhysicalRange,
    redistributor: PhysicalRange,
    redistributor_stride: Option<usize>,
}

impl<'a> GicV3<'a> {
    /// Select the unique enabled GICv3 of this description profile.
    pub fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let mut found = None;
        for node in tree.nodes() {
            if !node.compatible(b"arm,gic-v3")? || !node.enabled()? {
                continue;
            }
            if found.is_some() {
                return Err(Error::Conflict);
            }
            found = Some(Self::describe(node)?);
        }
        Ok(found)
    }

    fn describe(node: Node<'_, 'a>) -> Result<Self, Error> {
        if !node.compatible(b"arm,gic-v3")?
            || !node.enabled()?
            || node.property(b"interrupt-controller")? != Some(b"")
            || node.property(b"#interrupt-cells")? != Some(&3u32.to_be_bytes())
        {
            return Err(Error::Unsupported);
        }
        if cell(node.property(b"#redistributor-regions")?)?.is_some_and(|count| count != 1) {
            return Err(Error::Unsupported);
        }
        let redistributor_stride = node
            .property(b"redistributor-stride")?
            .map(|bytes| {
                let bytes: [u8; 8] = bytes.try_into().map_err(|_| Error::Format)?;
                let stride =
                    usize::try_from(u64::from_be_bytes(bytes)).map_err(|_| Error::Range)?;
                if stride < 0x2_0000 || !stride.is_multiple_of(0x1_0000) {
                    return Err(Error::Range);
                }
                Ok(stride)
            })
            .transpose()?;
        let distributor = node.register(0)?;
        let redistributor = node.register(1)?;
        if distributor.overlaps(redistributor)
            || !distributor.start().get().is_multiple_of(0x1_0000)
            || !redistributor.start().get().is_multiple_of(0x1_0000)
            || distributor.length().get() < 0x1_0000
            || redistributor.length().get() < 0x2_0000
        {
            return Err(Error::Range);
        }
        Ok(Self {
            source: node.id(),
            distributor,
            redistributor,
            redistributor_stride,
        })
    }

    pub fn source(self) -> NodeId<'a> {
        self.source
    }

    pub fn distributor(self) -> PhysicalRange {
        self.distributor
    }

    pub fn redistributor(self) -> PhysicalRange {
        self.redistributor
    }
}

/// The trigger declared for a peripheral interrupt in the GICv3 interrupt domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trigger {
    EdgeRising,
    LevelHigh,
}

fn interrupt_parent<'tree, 'a>(
    tree: &'tree DeviceTree<'a>,
    mut node: Node<'tree, 'a>,
) -> Result<Node<'tree, 'a>, Error> {
    loop {
        // An interrupt nexus changes the meaning of child cells and
        // requires a binding reader for that translation.
        if node.property(b"interrupt-map")?.is_some() {
            return Err(Error::Unsupported);
        }
        if let Some(handle) = cell(node.property(b"interrupt-parent")?)? {
            return tree.phandle(handle)?.ok_or(Error::Missing);
        }
        let parent = node.parent_id().ok_or(Error::Missing)?;
        node = tree.node(parent).ok_or(Error::Format)?;
        if node.property(b"#interrupt-cells")?.is_some() {
            return Ok(node);
        }
    }
}
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod registers;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub use registers::*;
