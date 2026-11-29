//! The shared Device Tree CPU identity scope, without native authority.

use crate::metal::platform::description::treaty::devicetree::{
    DeviceTree, Error, Node, NodeId, Nodes,
};

/// Original CPU parent and the scalar coordinate geometry it declares.
pub(super) struct Scope<'a> {
    tree: DeviceTree<'a>,
    source: NodeId<'a>,
    address_cells: usize,
}

/// Scalar facts of one direct CPU child before ISA interpretation.
pub(super) struct Candidate {
    pub(super) id: u64,
    pub(super) enabled: bool,
}

impl<'a> Scope<'a> {
    pub(super) fn read<const LIMIT: usize>(
        tree: &DeviceTree<'a>,
        validate: impl FnMut(&Node<'_, 'a>, Candidate) -> Result<(), Error>,
    ) -> Result<Option<Self>, Error> {
        let Some(parent) = tree.find_path(b"/cpus")? else {
            return Ok(None);
        };
        let address_cells = parent.address_cells()?;
        if !matches!(address_cells, 1 | 2) || parent.size_cells()? != 0 {
            return Err(Error::Unsupported);
        }
        let scope = Self {
            tree: *tree,
            source: parent.id(),
            address_cells,
        };
        scope.scan::<LIMIT>(validate)?;
        Ok(Some(scope))
    }

    pub(super) fn source(&self) -> NodeId<'a> {
        self.source
    }

    pub(super) fn nodes(&self) -> Nodes<'_, 'a> {
        self.tree.nodes()
    }

    /// Only original, immutable CPU children can belong to this scope.
    pub(super) fn candidate(&self, node: &Node<'_, 'a>) -> Option<Candidate> {
        self.decode(node).expect("validated CPU scope")
    }

    pub(super) fn find(&self, id: u64) -> Option<(Node<'_, 'a>, Candidate)> {
        for node in self.nodes() {
            if let Some(entry) = self.candidate(&node)
                && entry.id == id
            {
                return Some((node, entry));
            }
        }
        None
    }

    fn decode(&self, node: &Node<'_, 'a>) -> Result<Option<Candidate>, Error> {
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
            id,
            enabled: node.enabled()?,
        }))
    }

    /// Validate every direct CPU sibling and its unique scalar identity.
    /// The ISA owner supplies its existing capacity and native constraints.
    fn scan<const LIMIT: usize>(
        &self,
        mut visit: impl FnMut(&Node<'_, 'a>, Candidate) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut ids = [0; LIMIT];
        let mut count = 0;
        // Keep one tree iterator and borrow its current node. In unoptimized
        // boot images, moving Nodes and full Node values through stacked
        // iterator adapters consumes the caller's finite machine stack.
        for node in self.nodes() {
            let Some(entry) = self.decode(&node)? else {
                continue;
            };
            if count == LIMIT {
                return Err(Error::Capacity);
            }
            if ids[..count].contains(&entry.id) {
                return Err(Error::Conflict);
            }
            ids[count] = entry.id;
            count += 1;
            visit(&node, entry)?;
        }
        Ok(())
    }
}
