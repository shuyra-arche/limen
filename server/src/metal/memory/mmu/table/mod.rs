//! Owned translation table nodes, exact material and retirement.

use core::{mem, ptr};
use limen_treaty::model::PhysicalRange;

use crate::metal::{
    identity::treaty::Generation,
    memory::{
        allocator::treaty::{AllocationId, Retired},
        mmu::treaty::{TableFormat, TableMaterial, TableMaterialInfo},
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

#[cfg(limen_target)]
mod root;
#[cfg(limen_target)]
pub use root::Root;
#[cfg(limen_cooperative)]
pub use root::RootAddress;

pub(super) mod branch;
pub use branch::TableBranch;

#[cfg(limen_cooperative)]
pub(super) mod path;
#[cfg(limen_cooperative)]
pub(super) mod retirement;
#[cfg(limen_cooperative)]
pub use retirement::{Retirement, TableProgress};
#[cfg(limen_cooperative)]
pub(super) mod subtree;

/// Stable scope and generation of the original table page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TableId {
    store: usize,
    generation: Generation,
}

impl TableId {
    pub(crate) fn scope(self) -> usize {
        self.store
    }

    pub(crate) fn generation(self) -> Generation {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableError<Material> {
    Acquire(TurnAcquireError),
    Material(Material),
    Return(crate::metal::memory::allocator::treaty::Error),
    Layout,
    Scope,
    State,
    Occupied,
    Exhausted,
}

impl<Material> From<TurnAcquireError> for TableError<Material> {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

pub(in crate::metal::memory::mmu) struct TablePage<M: TableMaterial, F: TableFormat> {
    pub(in crate::metal::memory::mmu) material: M,
    pub(in crate::metal::memory::mmu) initialized: bool,
    pub(in crate::metal::memory::mmu) exposure: Exposure<F::RootBorrow>,
    pub(in crate::metal::memory::mmu) children: usize,
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) claims: F::Claims,
}

impl<M: TableMaterial, F: TableFormat> TablePage<M, F> {
    pub(in crate::metal::memory::mmu) fn physical(&self) -> PhysicalRange {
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

    #[cfg(limen_cooperative)]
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

    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) fn vacant_live(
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

    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) fn empty_live(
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
pub(in crate::metal::memory::mmu) enum Exposure<R> {
    Private,
    Child {
        parent: TableId,
        index: usize,
    },
    #[cfg_attr(not(limen_target), allow(dead_code))]
    Root(R),
    #[cfg(limen_cooperative)]
    Retiring(TableId),
}

pub(in crate::metal::memory::mmu) enum Node<M: TableMaterial, F: TableFormat> {
    Vacant,
    Constructing(M::Prepared),
    Admitted(TablePage<M, F>),
    #[cfg(limen_cooperative)]
    Returning {
        root: TableId,
        allocation: AllocationId,
    },
}

impl<M: TableMaterial, F: TableFormat> Node<M, F> {
    fn info(&self) -> Result<TableMaterialInfo<M::Id, M::Slot>, TableError<M::Error>> {
        match self {
            Self::Vacant => Err(TableError::State),
            Self::Constructing(prepared) => Ok(M::prepared_info(prepared)),
            Self::Admitted(page) => Ok(page.material.info()),
            #[cfg(limen_cooperative)]
            Self::Returning { .. } => Err(TableError::State),
        }
    }

    pub(in crate::metal::memory::mmu) fn private(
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

pub(in crate::metal::memory::mmu) struct State<M: TableMaterial, F: TableFormat> {
    generation: Option<Generation>,
    pub(in crate::metal::memory::mmu) node: Node<M, F>,
    pub(in crate::metal::memory::mmu) branches: Option<&'static mut [TableBranch<M, F>]>,
}

/// Permanent metadata for one owned table page at its admitted level.
pub struct TableStore<M: TableMaterial, F: TableFormat> {
    pub(in crate::metal::memory::mmu) format: F,
    pub(in crate::metal::memory::mmu) level: usize,
    pub(in crate::metal::memory::mmu) state: TurnLock<State<M, F>>,
}

impl<M: TableMaterial, F: TableFormat> TableStore<M, F> {
    /// Supply one node without additional branch slots.
    pub const fn new(format: F, level: usize) -> Self {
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

    const fn at_level(
        format: F,
        level: usize,
        branches: Option<&'static mut [TableBranch<M, F>]>,
    ) -> Self {
        Self {
            format,
            level,
            state: TurnLock::new(State {
                generation: None,
                node: Node::Vacant,
                branches,
            }),
        }
    }

    pub(crate) fn accepts_layout(&self, physical: PhysicalRange, mapped: usize) -> bool {
        self.format.layout(self.level).is_some_and(|shape| {
            physical.length() == shape.bytes
                && mapped.is_multiple_of(shape.alignment)
                && self.format.addresses_table(self.level, physical.start())
        })
    }

    pub(crate) fn plan_publication<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.state).expect("original TableStore");
    }

    pub(crate) fn check_publication(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<TableId, TableError<M::Error>> {
        let state = held.access(&self.state).expect("original TableStore");
        if !matches!(&state.node, Node::Vacant) {
            return Err(TableError::Occupied);
        }
        let generation = Generation::next(state.generation).ok_or(TableError::Exhausted)?;
        Ok(TableId {
            store: ptr::from_ref(self).addr(),
            generation,
        })
    }

    pub(crate) fn publish_preparation(
        &self,
        held: &mut TurnAccess<'_>,
        id: TableId,
        prepared: M::Prepared,
    ) {
        let state = held.access(&self.state).expect("original TableStore");
        assert!(matches!(&state.node, Node::Vacant));
        assert!(
            id.store == ptr::from_ref(self).addr()
                && Some(id.generation) == Generation::next(state.generation)
        );
        state.generation = Some(id.generation);
        state.node = Node::Constructing(prepared);
    }

    pub(in crate::metal::memory::mmu) fn check(
        &self,
        state: &State<M, F>,
        id: TableId,
    ) -> Result<(), TableError<M::Error>> {
        if id.store != ptr::from_ref(self).addr() || state.generation != Some(id.generation) {
            return Err(TableError::Scope);
        }
        Ok(())
    }

    pub(in crate::metal::memory::mmu) fn with_node<R>(
        &self,
        id: TableId,
        mode: TurnMode,
        apply: impl FnOnce(&mut Node<M, F>, &mut M::Turn<'_>) -> Result<R, TableError<M::Error>>,
    ) -> Result<R, TableError<M::Error>> {
        self.with_state(id, mode, |state, material| apply(&mut state.node, material))
    }

    fn with_state<R>(
        &self,
        id: TableId,
        mode: TurnMode,
        apply: impl FnOnce(&mut State<M, F>, &mut M::Turn<'_>) -> Result<R, TableError<M::Error>>,
    ) -> Result<R, TableError<M::Error>> {
        let cell = self.material_slot(id)?;
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("original TableStore");
        M::plan(cell, &mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell_locked) = M::together(cell, held, &self.state);
            self.check(state, id)?;
            apply(state, &mut cell_locked)
        })?
    }

    pub fn prepare(&self, id: TableId, mode: TurnMode) -> Result<(), TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            let Node::Constructing(construction) = node else {
                return Err(TableError::State);
            };
            M::prepare(construction, held).map_err(TableError::Material)
        })
    }

    /// Retain the original node, transfer the access and exhaust the unique
    /// construction holding as one commit.
    pub fn accept(&self, id: TableId, mode: TurnMode) -> Result<(), TableError<M::Error>> {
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
                #[cfg(limen_cooperative)]
                claims: self.format.claims(self.level),
            });
            Ok(())
        })
    }

    /// Close the exact construction branch without ending its retained duties.
    pub fn shut(&self, id: TableId) -> Result<(), TableError<M::Error>> {
        self.state.acquire(|state| {
            self.check(state, id)?;
            let Node::Constructing(construction) = &mut state.node else {
                return Err(TableError::State);
            };
            M::shut(construction);
            Ok(())
        })?
    }

    pub fn material(&self, id: TableId) -> Result<(M::Id, PhysicalRange), TableError<M::Error>> {
        self.state.acquire(|state| {
            self.check(state, id)?;
            let material = state.node.info()?;
            Ok((material.identity, material.physical))
        })?
    }

    /// Recover the original node decision from the exact issued allocation.
    /// A later generation at the same address is a separate material.
    pub fn locate(
        &self,
        allocation: AllocationId,
    ) -> Result<Option<TableId>, TableError<M::Error>> {
        Ok(self.state.acquire(|state| {
            #[cfg(limen_cooperative)]
            let retained = if let Node::Returning { allocation, .. } = &state.node {
                *allocation
            } else {
                state.node.info().ok()?.allocation
            };
            #[cfg(not(limen_cooperative))]
            let retained = state.node.info().ok()?.allocation;
            (retained == allocation).then(|| TableId {
                store: ptr::from_ref(self).addr(),
                generation: state.generation.expect("live node generation"),
            })
        })?)
    }

    /// Initialize an original private node to the native invalid descriptors.
    pub fn initialize(&self, id: TableId, mode: TurnMode) -> Result<(), TableError<M::Error>> {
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

    pub(in crate::metal::memory::mmu) fn material_slot(
        &self,
        id: TableId,
    ) -> Result<&'static M::Slot, TableError<M::Error>> {
        self.state.acquire(|state| {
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
        receiver: &mut Option<Retired>,
        mode: TurnMode,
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
