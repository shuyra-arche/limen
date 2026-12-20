//! One private directory per construction. Only complete native prefixes
//! occupy positions. A hole has no charge unless a private path is prepaid.
use super::Node;
use crate::{
    basis::material::table::{CellPage, TableError},
    utils::sync::treaty::TurnMode::Fast,
};
use metal::{
    memory::mmu::{
        internal::{
            InternalFormat, OwnedTable, PAGE_BYTES,
            layout::{Mapping, Pages, Path, Plan, link},
            map_leaf, map_user_leaf,
        },
        table::TableId,
        treaty::{LeafAccess, Memory, Privilege},
    },
    model::{InternalAddress, PhysicalAddress},
};

#[derive(Clone, Copy)]
struct Position {
    level: usize,
    base: u64,
    node: Option<Node>,
}

pub struct Tree<const N: usize> {
    format: InternalFormat,
    positions: [Position; N],
    count: usize,
    issued: usize,
}

impl<const N: usize> Tree<N> {
    pub fn new(format: InternalFormat) -> Self {
        Self {
            format,
            positions: [Position {
                level: 0,
                base: 0,
                node: None,
            }; N],
            count: 0,
            issued: 0,
        }
    }

    pub(super) fn format(&self) -> InternalFormat {
        self.format
    }
    pub(super) fn unpaid(&self) -> usize {
        self.count - self.issued
    }
    pub(super) fn fanout(&self) -> usize {
        let paths = &self.positions[..self.count];
        paths
            .iter()
            .filter(|p| p.level > 0)
            .map(|parent| {
                paths
                    .iter()
                    .filter(|child| {
                        child.level + 1 == parent.level
                            && Path::new(self.format, InternalAddress::new(child.base))
                                .is_ok_and(|path| path.base(parent.level) == Some(parent.base))
                    })
                    .count()
            })
            .max()
            .unwrap_or(0)
    }
    pub fn count(&self) -> usize {
        self.count
    }

    /// Preflight a complete branch before consuming any CellPage.
    pub fn reserve(&mut self, address: InternalAddress) -> Result<(), TableError> {
        if self.issued != 0 {
            return Err(TableError::Occupied);
        }
        let path = Path::new(self.format, address).map_err(|_| TableError::Layout)?;
        let mut end = self.count;
        for level in 0..path.indices().len() {
            let base = path.base(level).ok_or(TableError::Layout)?;
            if self.positions[..end]
                .iter()
                .any(|p| p.level == level && p.base == base)
            {
                continue;
            }
            *self.positions.get_mut(end).ok_or(TableError::Exhausted)? = Position {
                level,
                base,
                node: None,
            };
            end += 1;
        }
        self.count = end;
        Ok(())
    }

    pub fn reserve_user(
        &mut self,
        leaves: &[(usize, usize, LeafAccess)],
    ) -> Result<(), TableError> {
        if leaves.is_empty() {
            return Err(TableError::Layout);
        }
        let original = self.count;
        for (i, &(va, pa, access)) in leaves.iter().enumerate() {
            let address = InternalAddress::new(va as u64);
            let result = if leaves[..i].iter().any(|l| l.0 == va) {
                Err(TableError::Occupied)
            } else if !self.format.accepts_page(
                address,
                PhysicalAddress::new(pa as u64),
                Privilege::User,
                access,
                Memory::Normal,
            ) {
                Err(TableError::Layout)
            } else {
                self.reserve(address)
            };
            if let Err(error) = result {
                self.count = original;
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn reserve_shared(&mut self, plan: &Plan<'_>) -> Result<(), TableError> {
        let original = self.count;
        if let Err(error) = plan.prefixes(self.format, |va| self.reserve(va).is_ok()) {
            self.count = original;
            return Err(
                if error == metal::memory::mmu::internal::layout::Error::Capacity {
                    TableError::Exhausted
                } else {
                    TableError::Layout
                },
            );
        }
        Ok(())
    }

    /// Reserve the whole supervisor tree as one transaction. A machine
    /// bridge must never consume a guard or hole within frozen Shared.
    pub fn reserve_kernel(
        &mut self,
        shared: Option<(&Plan<'_>, Pages)>,
        private: &[InternalAddress],
        bridge: &[Mapping],
    ) -> Result<(), TableError> {
        if self.count != 0 {
            return Err(TableError::Occupied);
        }
        let result = (|| {
            if let Some((plan, _)) = shared {
                self.reserve_shared(plan)?;
            }
            for &address in private {
                if !address.get().is_multiple_of(PAGE_BYTES) {
                    return Err(TableError::Layout);
                }
                if let Some((plan, _)) = shared {
                    let page = address
                        .range(metal::model::ByteLength::new(PAGE_BYTES))
                        .ok_or(TableError::Layout)?;
                    if plan.conflict(page).is_some() {
                        return Err(TableError::Occupied);
                    }
                }
                if bridge.iter().any(|m| {
                    m.virtual_pages.start() <= address.get()
                        && u128::from(address.get()) < m.virtual_pages.end()
                }) {
                    return Err(TableError::Occupied);
                }
                self.reserve(address)?;
            }
            for (i, &mapping) in bridge.iter().enumerate() {
                let pages = mapping.virtual_pages;
                if let Some((plan, protected)) = shared {
                    plan.check_bridge(mapping, protected)
                        .map_err(|error| match error {
                            metal::memory::mmu::internal::layout::Error::Overlap => {
                                TableError::Occupied
                            }
                            _ => TableError::Layout,
                        })?;
                }
                for &prior in &bridge[..i] {
                    if prior.virtual_pages.intersects(pages)
                        || mapping
                            .incompatible_alias(prior)
                            .map_err(|_| TableError::Layout)?
                    {
                        return Err(TableError::Occupied);
                    }
                }
                mapping
                    .validate(self.format)
                    .map_err(|_| TableError::Layout)?;
                mapping
                    .prefixes(|address| self.reserve(address).is_ok())
                    .map_err(|_| TableError::Exhausted)?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.count = 0;
        }
        result
    }

    /// Preserve an issued prefix on a material refusal. Resume from the first
    /// unpaid position, never by issuing a different root over the old one.
    pub(super) fn fund<E>(
        &mut self,
        mut issue: impl FnMut(usize, u64) -> Result<Node, E>,
    ) -> Result<(), E> {
        while self.issued < self.count {
            let p = &mut self.positions[self.issued];
            p.node = Some(issue(p.level, p.base)?);
            self.issued += 1;
        }
        Ok(())
    }

    pub fn nodes(
        &self,
    ) -> impl Iterator<Item = (u64, &'static OwnedTable<CellPage>, TableId)> + Clone + '_ {
        self.positions[..self.issued]
            .iter()
            .filter_map(|p| p.node.map(|(store, id)| (p.base, store, id)))
    }

    fn leaf(&self, address: InternalAddress) -> Result<(Node, usize), TableError> {
        if self.issued != self.count || !address.get().is_multiple_of(PAGE_BYTES) {
            return Err(TableError::Layout);
        }
        let path = Path::new(self.format, address).map_err(|_| TableError::Layout)?;
        let node = self.positions[..self.issued]
            .iter()
            .find(|p| p.level == 0 && Some(p.base) == path.base(0))
            .and_then(|p| p.node)
            .ok_or(TableError::Layout)?;
        Ok((node, path.indices()[0]))
    }

    pub fn read_private(&self, address: InternalAddress) -> Result<u64, TableError> {
        let ((store, id), index) = self.leaf(address)?;
        metal::memory::mmu::internal::read_private(store, id, index, Fast)
    }

    /// # Safety
    /// Retain the physical page with its original rights and attributes
    /// for all later use of this supervisor mapping.
    pub unsafe fn map(
        &self,
        va: InternalAddress,
        pa: PhysicalAddress,
        access: LeafAccess,
        memory: Memory,
    ) -> Result<Node, TableError> {
        let ((store, id), index) = self.leaf(va)?;
        unsafe { map_leaf(store, id, index, pa, access, memory, Fast) }?;
        Ok((store, id))
    }

    /// # Safety
    /// Retain every original backing and permission through withdrawal.
    pub unsafe fn populate(&self, plan: &Plan<'_>) -> Result<(), TableError> {
        use metal::memory::mmu::internal::layout::BuildError;
        plan.populate(self.format, |va, pa, access, memory| {
            unsafe { self.map(va, pa, access, memory) }.map(|_| ())
        })
        .map_err(|e| match e {
            BuildError::Plan(_) => TableError::Layout,
            BuildError::Table(e) => e,
        })
    }

    pub fn finish(&self) -> Result<Node, TableError> {
        if self.issued != self.count {
            return Err(TableError::Layout);
        }
        let root = link(self.format, self.nodes(), Fast)?;
        self.nodes()
            .find(|(_, _, id)| *id == root)
            .map(|(_, store, id)| (store, id))
            .ok_or(TableError::Layout)
    }

    /// # Safety
    /// Keep the exact User pages and permissions through retirement.
    pub unsafe fn map_user(
        &self,
        leaves: &[(usize, usize, LeafAccess)],
    ) -> Result<Node, TableError> {
        for &(va, pa, access) in leaves {
            let ((store, id), index) = self.leaf(InternalAddress::new(va as u64))?;
            unsafe {
                map_user_leaf(
                    store,
                    id,
                    index,
                    PhysicalAddress::new(pa as u64),
                    access,
                    Fast,
                )
            }?;
        }
        self.finish()
    }
}
