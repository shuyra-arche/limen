//! CPU descriptions with original sources, without native authority.

use crate::metal::platform::description::treaty::devicetree::{
    DeviceTree, Error, Node, NodeId, Nodes,
};

/// One described CPU. Identity and enabled state do not install a Processor.
#[derive(Debug)]
pub struct Cpu<S> {
    source: S,
    identity: u64,
    enabled: bool,
}

impl<S> Cpu<S> {
    pub(super) const fn new(source: S, identity: u64, enabled: bool) -> Self {
        Self {
            source,
            identity,
            enabled,
        }
    }

    pub const fn id(&self) -> u64 {
        self.identity
    }

    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    pub const fn origin(&self) -> &S {
        &self.source
    }
}

impl<'tree, 'a> Cpu<Node<'tree, 'a>> {
    pub fn source(&self) -> NodeId<'a> {
        self.source.id()
    }

    pub fn node(&self) -> &Node<'tree, 'a> {
        self.origin()
    }
}

/// Original CPU parent and the scalar coordinate geometry it declares.
pub(super) struct Scope<'a> {
    tree: DeviceTree<'a>,
    source: NodeId<'a>,
    address_cells: usize,
}

/// Scalar facts of one direct CPU child before ISA interpretation.
struct Candidate {
    id: u64,
    enabled: bool,
}

impl<'a> Scope<'a> {
    pub(super) fn read<const LIMIT: usize>(
        tree: &DeviceTree<'a>,
        validate: impl FnMut(u64) -> Result<(), Error>,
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

    /// Only original, immutable CPU children can belong to this scope.
    fn candidate(&self, node: &Node<'_, 'a>) -> Option<Candidate> {
        self.decode(node).expect("validated CPU scope")
    }

    pub(super) fn identify(&self, node: &Node<'_, 'a>) -> Option<u64> {
        self.candidate(node).map(|entry| entry.id)
    }

    pub(super) fn find(&self, id: u64) -> Option<Cpu<Node<'_, 'a>>> {
        for node in self.tree.nodes() {
            if let Some(entry) = self.candidate(&node)
                && entry.id == id
            {
                return Some(Cpu::new(node, entry.id, entry.enabled));
            }
        }
        None
    }

    pub(super) fn candidates(&self) -> impl Iterator<Item = Cpu<Node<'_, 'a>>> + '_ {
        Candidates {
            scope: self,
            nodes: self.tree.nodes(),
        }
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
        mut visit: impl FnMut(u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut ids = [0; LIMIT];
        let mut count = 0;
        // Keep one tree iterator and borrow its current node. In unoptimized
        // boot images, moving Nodes and full Node values through stacked
        // iterator adapters consumes the caller's finite machine stack.
        for node in self.tree.nodes() {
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
            visit(entry.id)?;
        }
        Ok(())
    }
}

// Keep one original cursor; do not build a chain of Node-valued adapters.
struct Candidates<'tree, 'a> {
    scope: &'tree Scope<'a>,
    nodes: Nodes<'tree, 'a>,
}

impl<'tree, 'a> Iterator for Candidates<'tree, 'a> {
    type Item = Cpu<Node<'tree, 'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        for node in self.nodes.by_ref() {
            if let Some(entry) = self.scope.candidate(&node) {
                return Some(Cpu::new(node, entry.id, entry.enabled));
            }
        }
        None
    }
}
