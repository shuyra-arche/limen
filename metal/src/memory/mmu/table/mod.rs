//! Owned translation table nodes, exact material and retirement.

use crate::model::PhysicalRange;
use core::{mem, ptr};

use crate::memory::mmu::treaty::{TableFormat, TableMaterial, TableMaterialInfo};

use super::treaty::AcquireError;
use core::num::NonZeroU32 as Generation;
pub(super) fn next_generation(previous: Option<Generation>) -> Option<Generation> {
    match previous {
        Some(n) => n.checked_add(1),
        None => Some(Generation::MIN),
    }
}

mod root;
pub use root::Root;
pub use root::RootAddress;

pub(super) mod branch;
pub use branch::TableBranch;

pub(super) mod path;
pub(super) mod retirement;
pub use retirement::{Retirement, TableProgress};
pub(super) mod subtree;

/// Stable scope and generation of the original table page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableId {
    store: usize,
    generation: Generation,
}

impl TableId {
    pub fn scope(self) -> usize {
        self.store
    }

    pub fn generation(self) -> Generation {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableError<Material> {
    Acquire(AcquireError),
    Material(Material),
    Return(Material),
    Layout,
    Scope,
    State,
    Occupied,
    Exhausted,
}

impl<Material> From<AcquireError> for TableError<Material> {
    fn from(error: AcquireError) -> Self {
        Self::Acquire(error)
    }
}

pub(in crate::memory::mmu) struct TablePage<M: TableMaterial, F: TableFormat> {
    pub(in crate::memory::mmu) material: M,
    pub(in crate::memory::mmu) initialized: bool,
    pub(in crate::memory::mmu) exposure: Exposure<F::RootBorrow>,
    pub(in crate::memory::mmu) children: usize,
    pub(in crate::memory::mmu) claims: F::Claims,
}

impl<M: TableMaterial, F: TableFormat> TablePage<M, F> {
    pub(in crate::memory::mmu) fn physical(&self) -> PhysicalRange {
        self.material.info().physical
    }

    pub(super) fn entry<'held>(
        &self,
        held: &'held mut M::Turn<'_>,
        format: F,
        level: usize,
        index: usize,
    ) -> Result<&'held mut F::PrivateEntry, TableError<M::Error>> {
        let bytes = self.material.bytes(held).map_err(TableError::Material)?;
        format
            .private_entry(level, bytes, index)
            .ok_or(TableError::Layout)
    }

    fn read_live(
        &self,
        held: &mut M::Turn<'_>,
        format: F,
        level: usize,
        index: usize,
    ) -> Result<F::Entry, TableError<M::Error>> {
        let bytes = unsafe { self.material.live(held) }.map_err(TableError::Material)?;
        unsafe { format.read_live(level, bytes, index) }.ok_or(TableError::Layout)
    }

    pub(in crate::memory::mmu) fn vacant_live(
        &self,
        held: &mut M::Turn<'_>,
        format: F,
        level: usize,
        index: usize,
    ) -> Result<bool, TableError<M::Error>> {
        if format
            .layout(level)
            .is_none_or(|layout| index >= layout.entries)
        {
            return Err(TableError::Layout);
        }
        if format.claimed(&self.claims, index)
            || matches!(self.exposure, Exposure::Root(root) if format.borrowed(root, index))
        {
            return Ok(false);
        }
        Ok(self.read_live(held, format, level, index)? == format.empty(level))
    }

    pub(in crate::memory::mmu) fn empty_live(
        &self,
        held: &mut M::Turn<'_>,
        format: F,
        level: usize,
    ) -> Result<bool, TableError<M::Error>> {
        if self.children != 0 {
            return Ok(false);
        }
        let entries = format.layout(level).ok_or(TableError::Layout)?.entries;
        for index in 0..entries {
            if !self.vacant_live(held, format, level, index)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::memory::mmu) enum Exposure<R> {
    Private,
    Child { parent: TableId, index: usize },
    Root(R),
    Retiring(TableId),
}

pub(in crate::memory::mmu) enum Node<M: TableMaterial, F: TableFormat> {
    Vacant,
    Constructing(M::Prepared),
    Admitted(TablePage<M, F>),
    Returning {
        root: TableId,
        allocation: M::Allocation,
    },
}

impl<M: TableMaterial, F: TableFormat> Node<M, F> {
    fn info(
        &self,
    ) -> Result<TableMaterialInfo<M::Id, M::Slot, M::Allocation>, TableError<M::Error>> {
        match self {
            Self::Vacant => Err(TableError::State),
            Self::Constructing(prepared) => Ok(M::prepared_info(prepared)),
            Self::Admitted(page) => Ok(page.material.info()),
            Self::Returning { .. } => Err(TableError::State),
        }
    }

    pub(in crate::memory::mmu) fn private(
        &mut self,
    ) -> Result<&mut TablePage<M, F>, TableError<M::Error>> {
        match self {
            Self::Admitted(page) if page.initialized && page.exposure == Exposure::Private => {
                Ok(page)
            }
            _ => Err(TableError::State),
        }
    }

    pub(super) fn entry<'held>(
        &mut self,
        held: &'held mut M::Turn<'_>,
        format: F,
        level: usize,
        index: usize,
    ) -> Result<&'held mut F::PrivateEntry, TableError<M::Error>> {
        self.private()?.entry(held, format, level, index)
    }
}

pub(in crate::memory::mmu) struct State<M: TableMaterial, F: TableFormat> {
    generation: Option<Generation>,
    pub(in crate::memory::mmu) node: Node<M, F>,
    pub(in crate::memory::mmu) branches: Option<&'static mut [TableBranch<M, F>]>,
}

/// Permanent metadata for one owned table page at its admitted level.
pub struct TableStore<M: TableMaterial, F: TableFormat> {
    pub(in crate::memory::mmu) format: F,
    pub(in crate::memory::mmu) level: usize,
    pub(in crate::memory::mmu) state: M::Lock<State<M, F>>,
}

impl<M: TableMaterial, F: TableFormat> TableStore<M, F> {
    /// Supply one node without additional branch slots.
    pub fn new(format: F, level: usize) -> Self {
        Self::at_level(format, level, None)
    }

    /// Supply permanent metadata for the given level and child capacity.
    pub fn for_level(
        format: F,
        level: usize,
        branches: &'static mut [TableBranch<M, F>],
    ) -> Option<Self> {
        if format
            .layout(level)
            .is_none_or(|shape| branches.len() > shape.entries)
            || (level == 0 && !branches.is_empty())
            || !branches.iter().all(TableBranch::is_empty)
        {
            return None;
        }
        Some(Self::at_level(format, level, Some(branches)))
    }

    fn at_level(
        format: F,
        level: usize,
        branches: Option<&'static mut [TableBranch<M, F>]>,
    ) -> Self {
        Self {
            format,
            level,
            state: M::lock(State {
                generation: None,
                node: Node::Vacant,
                branches,
            }),
        }
    }

    pub fn accepts_layout(&self, physical: PhysicalRange, mapped: usize) -> bool {
        self.format.layout(self.level).is_some_and(|shape| {
            physical.length().get() == shape.bytes
                && mapped.is_multiple_of(shape.alignment)
                && self
                    .format
                    .addresses_table(self.level, physical.start().get())
        })
    }

    pub fn plan_publication<'a>(&'a self, plan: &mut M::Plan<'a, '_>) {
        M::include(plan, &self.state).expect("original TableStore");
    }

    pub fn check_publication(
        &self,
        held: &mut M::Access<'_>,
    ) -> Result<TableId, TableError<M::Error>> {
        let state = M::access(held, &self.state).expect("original TableStore");
        if !matches!(&state.node, Node::Vacant) {
            return Err(TableError::Occupied);
        }
        let generation = next_generation(state.generation).ok_or(TableError::Exhausted)?;
        Ok(TableId {
            store: ptr::from_ref(self).addr(),
            generation,
        })
    }

    pub fn publish_preparation(
        &self,
        held: &mut M::Access<'_>,
        id: TableId,
        prepared: M::Prepared,
    ) {
        let state = M::access(held, &self.state).expect("original TableStore");
        assert!(matches!(&state.node, Node::Vacant));
        assert!(
            id.store == ptr::from_ref(self).addr()
                && Some(id.generation) == next_generation(state.generation)
        );
        state.generation = Some(id.generation);
        state.node = Node::Constructing(prepared);
    }

    pub(in crate::memory::mmu) fn check(
        &self,
        state: &State<M, F>,
        id: TableId,
    ) -> Result<(), TableError<M::Error>> {
        if id.store != ptr::from_ref(self).addr() || state.generation != Some(id.generation) {
            return Err(TableError::Scope);
        }
        Ok(())
    }

    /// Borrow the original material under the caller's existing protection.
    /// The slot must belong to that same joint acquisition. The material
    /// provider verifies its identity before granting any byte access.
    ///
    /// # Safety
    /// Hold this table and its actual material in the same acquisition.
    /// Maintain private descriptor and exposure invariants across the borrow.
    pub unsafe fn private_material_in<'held>(
        &'held self,
        id: TableId,
        slot: &'held M::Slot,
        held: &'held mut M::Access<'_>,
    ) -> Result<(&'held M, M::Turn<'held>), TableError<M::Error>> {
        let (state, turn) = M::together(slot, held, &self.state);
        self.check(state, id)?;
        Ok((&state.node.private()?.material, turn))
    }

    pub(in crate::memory::mmu) fn with_node<R>(
        &self,
        id: TableId,
        mode: M::Mode,
        apply: impl FnOnce(&mut Node<M, F>, &mut M::Turn<'_>) -> Result<R, TableError<M::Error>>,
    ) -> Result<R, TableError<M::Error>> {
        self.with_state(id, mode, |state, material| apply(&mut state.node, material))
    }

    fn with_state<R>(
        &self,
        id: TableId,
        mode: M::Mode,
        apply: impl FnOnce(&mut State<M, F>, &mut M::Turn<'_>) -> Result<R, TableError<M::Error>>,
    ) -> Result<R, TableError<M::Error>> {
        let cell = self.material_slot(id)?;
        let mut work = M::workspace::<2>();
        let mut plan = M::start_plan(&mut work);
        M::include(&mut plan, &self.state).expect("original TableStore");
        M::plan(cell, &mut plan);
        M::acquire(plan, mode, |held| {
            let (state, mut cell_locked) = M::together(cell, held, &self.state);
            self.check(state, id)?;
            apply(state, &mut cell_locked)
        })?
    }

    pub fn prepare(&self, id: TableId, mode: M::Mode) -> Result<(), TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            let Node::Constructing(construction) = node else {
                return Err(TableError::State);
            };
            M::prepare(construction, held).map_err(TableError::Material)
        })
    }

    /// Retain the original node and accept its unique private preparation
    /// and access as one commit.
    pub fn accept(&self, id: TableId, mode: M::Mode) -> Result<(), TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            match node {
                Node::Admitted(_) => return Ok(()),
                Node::Constructing(_) => {}
                _ => return Err(TableError::State),
            }
            let Node::Constructing(prepared) = mem::replace(node, Node::Vacant) else {
                unreachable!("only the original preparation moves")
            };
            let material = match M::accept(prepared, held) {
                Ok(material) => material,
                Err((prepared, error)) => {
                    *node = Node::Constructing(prepared);
                    return Err(error);
                }
            };
            *node = Node::Admitted(TablePage {
                material,
                initialized: false,
                exposure: Exposure::Private,
                children: 0,
                claims: self.format.claims(self.level),
            });
            Ok(())
        })
    }

    /// Shut the exact private preparation without ending its retained duties.
    pub fn shut(&self, id: TableId) -> Result<(), TableError<M::Error>> {
        M::with_lock(&self.state, |state| {
            self.check(state, id)?;
            let Node::Constructing(construction) = &mut state.node else {
                return Err(TableError::State);
            };
            M::shut(construction);
            Ok(())
        })?
    }

    pub fn material(&self, id: TableId) -> Result<(M::Id, PhysicalRange), TableError<M::Error>> {
        M::with_lock(&self.state, |state| {
            self.check(state, id)?;
            let material = state.node.info()?;
            Ok((material.identity, material.physical))
        })?
    }

    /// Recover the original node decision from the exact issued allocation.
    /// A later generation at the same address is a separate material.
    pub fn locate(
        &self,
        allocation: M::Allocation,
    ) -> Result<Option<TableId>, TableError<M::Error>> {
        Ok(M::with_lock(&self.state, |state| {
            let retained = if let Node::Returning { allocation, .. } = &state.node {
                *allocation
            } else {
                state.node.info().ok()?.allocation
            };
            (retained == allocation).then(|| TableId {
                store: ptr::from_ref(self).addr(),
                generation: state.generation.expect("live node generation"),
            })
        })?)
    }

    /// Initialize an original private node to the native invalid descriptors.
    pub fn initialize(&self, id: TableId, mode: M::Mode) -> Result<(), TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Private {
                return Err(TableError::State);
            }
            if !page.initialized {
                let bytes = page.material.bytes(held).map_err(TableError::Material)?;
                if !self.format.initialize(self.level, bytes) {
                    return Err(TableError::Layout);
                }
                page.initialized = true;
            }
            Ok(())
        })
    }

    pub(in crate::memory::mmu) fn material_slot(
        &self,
        id: TableId,
    ) -> Result<&'static M::Slot, TableError<M::Error>> {
        M::with_lock(&self.state, |state| {
            self.check(state, id)?;
            state.node.info().map(|material| material.slot)
        })?
    }

    /// End this node's private access and transfer the exact material's
    /// retirement to a preallocated receiver. The allocator still owns refund.
    ///
    /// # Safety
    /// The receiver belongs to the durable owner of the original return.
    pub unsafe fn retire_private(
        &self,
        id: TableId,
        receiver: &mut Option<M::Retired>,
        mode: M::Mode,
    ) -> Result<(), TableError<M::Error>> {
        if receiver.is_some() {
            return Err(TableError::Occupied);
        }
        self.with_node(id, mode, |node, held| {
            let retired = match node {
                Node::Constructing(prepared) => M::abort(prepared, held, id),
                Node::Admitted(page)
                    if page.exposure == Exposure::Private && page.children == 0 =>
                {
                    // The node is unreachable and its original private access ends here.
                    unsafe { page.material.retire(held, id) }
                }
                _ => return Err(TableError::State),
            }
            .map_err(TableError::Material)?;
            *receiver = Some(retired);
            *node = Node::Vacant;
            Ok(())
        })
    }
}
