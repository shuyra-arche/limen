//! The shared Device Tree CPU identity scope, without native authority.

use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node, NodeId};

/// Original CPU parent and the scalar coordinate geometry it declares.
pub(super) struct Scope<'a> {
    source: NodeId<'a>,
    address_cells: usize,
}

/// One direct CPU child in the original scope, before ISA interpretation.
pub(super) struct Candidate<'tree, 'a> {
    pub(super) node: Node<'tree, 'a>,
    pub(super) id: u64,
    pub(super) enabled: bool,
}

impl<'a> Scope<'a> {
    pub(super) fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let Some(parent) = tree.find_path(b"/cpus")? else {
            return Ok(None);
        };
        let address_cells = parent.address_cells()?;
        if !matches!(address_cells, 1 | 2) || parent.size_cells()? != 0 {
            return Err(Error::Unsupported);
        }
        Ok(Some(Self {
            source: parent.id(),
            address_cells,
        }))
    }

    pub(super) fn node<'tree>(&self, tree: &'tree DeviceTree<'a>) -> Option<Node<'tree, 'a>> {
        tree.node(self.source)
    }

    pub(super) fn candidate<'tree>(
        &self,
        node: Node<'tree, 'a>,
    ) -> Result<Option<Candidate<'tree, 'a>>, Error> {
        if node.parent_id() != Some(self.source) {
            return Ok(None);
        }
        let cpu_name = node.name() == b"cpu" || node.name().starts_with(b"cpu@");
        if node.string(b"device_type")? != Some(b"cpu") {
            return if cpu_name {
                Err(Error::Format)
            } else {
                Ok(None)
            };
        }
        let register = node.property(b"reg")?.ok_or(Error::Missing)?;
        let id = match self.address_cells {
            1 => u64::from(u32::from_be_bytes(
                register.try_into().map_err(|_| Error::Format)?,
            )),
            2 => u64::from_be_bytes(register.try_into().map_err(|_| Error::Format)?),
            _ => unreachable!("validated CPU address cell count"),
        };
        Ok(Some(Candidate {
            node,
            id,
            enabled: node.enabled()?,
        }))
    }

    pub(super) fn entries<'tree>(
        &'tree self,
        tree: &'tree DeviceTree<'a>,
    ) -> impl Iterator<Item = Result<Candidate<'tree, 'a>, Error>> + 'tree {
        tree.nodes()
            .filter_map(move |node| self.candidate(node).transpose())
    }

    /// Validate every direct CPU sibling and its unique scalar identity.
    /// The ISA owner supplies its existing capacity and native constraints.
    pub(super) fn scan<'tree, const LIMIT: usize>(
        &'tree self,
        tree: &'tree DeviceTree<'a>,
        mut visit: impl FnMut(Candidate<'tree, 'a>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.node(tree).ok_or(Error::Conflict)?;
        let mut ids = [0; LIMIT];
        for (index, entry) in self.entries(tree).enumerate() {
            let entry = entry?;
            if index == LIMIT {
                return Err(Error::Capacity);
            }
            if ids[..index].contains(&entry.id) {
                return Err(Error::Conflict);
            }
            ids[index] = entry.id;
            visit(entry)?;
        }
        Ok(())
    }
}
