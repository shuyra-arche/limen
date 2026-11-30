//! Owned translation table nodes, exact material and retirement.

use core::{mem, ptr};
use limen_treaty::model::{PhysicalAddress, PhysicalRange};

use crate::metal::{
    identity::treaty::Generation,
    memory::{
        allocator::treaty::{AllocationId, Retired},
        mmu::treaty::{
            LeafAccess, Memory, SwitchError, TableFormat, TableMaterial, TableMaterialInfo,
            descriptor::{self, Descriptor},
        },
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

#[cfg(limen_cooperative)]
use super::internal::format::CLAIM_WORDS;

pub(super) mod branch;
pub use branch::TableBranch;

#[cfg(limen_cooperative)]
pub(super) mod retirement;
#[cfg(limen_cooperative)]
pub use retirement::TableProgress;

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
    Switch(SwitchError),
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

pub(in crate::metal::memory::mmu) struct TablePage<M: TableMaterial> {
    pub(in crate::metal::memory::mmu) material: M,
    pub(in crate::metal::memory::mmu) initialized: bool,
    pub(in crate::metal::memory::mmu) exposure: Exposure,
    pub(in crate::metal::memory::mmu) children: usize,
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) claims: [u64; CLAIM_WORDS],
}

impl<M: TableMaterial> TablePage<M> {
    pub(in crate::metal::memory::mmu) fn physical(&self) -> PhysicalRange {
        self.material.info().physical
    }

    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) fn live_entry(
        &self,
        held: &mut M::Turn<'_>,
        index: usize,
    ) -> Result<descriptor::LiveEntry, TableError<M::Error>> {
        let bytes = unsafe { self.material.live(held) }.map_err(TableError::Material)?;
        descriptor::LiveEntry::locate(bytes, index).ok_or(TableError::Layout)
    }

    pub(in crate::metal::memory::mmu) fn entry<'held>(
        &self,
        held: &'held mut M::Turn<'_>,
        index: usize,
    ) -> Result<&'held mut Descriptor, TableError<M::Error>> {
        let bytes = self.material.bytes(held).map_err(TableError::Material)?;
        let entries = descriptor::entries(bytes).ok_or(TableError::Layout)?;
        entries.get_mut(index).ok_or(TableError::Layout)
    }

    pub(in crate::metal::memory::mmu) fn read(raw: &Descriptor) -> u64 {
        // The private node is initialized before it grants descriptor access.
        unsafe { descriptor::decode(raw) }
    }

    pub(in crate::metal::memory::mmu) fn write(raw: &mut Descriptor, value: u64) {
        descriptor::encode(raw, value);
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::metal::memory::mmu) enum Exposure {
    Private,
    Child {
        parent: TableId,
        index: usize,
    },
    #[cfg(limen_target)]
    Local {
        borrowed: Option<BorrowedBranch>,
    },
    #[cfg(limen_cooperative)]
    Retiring(TableId),
}

#[cfg(limen_target)]
/// An actual original firmware subtree retained through a local successor.
/// Its storage is never a second owned TablePage.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::metal::memory::mmu) struct BorrowedBranch {
    pub(in crate::metal::memory::mmu) original: PhysicalAddress,
    pub(in crate::metal::memory::mmu) index: usize,
    pub(in crate::metal::memory::mmu) descriptor: u64,
}

pub(in crate::metal::memory::mmu) enum Node<M: TableMaterial> {
    Vacant,
    Constructing(M::Prepared),
    Admitted(TablePage<M>),
    #[cfg(limen_cooperative)]
    Returning {
        root: TableId,
        allocation: AllocationId,
    },
}

impl<M: TableMaterial> Node<M> {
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
    ) -> Result<&mut TablePage<M>, TableError<M::Error>> {
        match self {
            Self::Admitted(page) if page.initialized && page.exposure == Exposure::Private => {
                Ok(page)
            }
            _ => Err(TableError::State),
        }
    }

    pub(in crate::metal::memory::mmu) fn entry<'held>(
        &mut self,
        held: &'held mut M::Turn<'_>,
        index: usize,
    ) -> Result<&'held mut Descriptor, TableError<M::Error>> {
        self.private()?.entry(held, index)
    }
}

pub(in crate::metal::memory::mmu) struct State<M: TableMaterial> {
    generation: Option<Generation>,
    pub(in crate::metal::memory::mmu) node: Node<M>,
    pub(in crate::metal::memory::mmu) branches: Option<&'static mut [TableBranch<M>]>,
}

/// Permanent metadata for one owned Internal table page at its native level.
pub struct TableStore<M: TableMaterial> {
    pub(in crate::metal::memory::mmu) format: TableFormat,
    pub(in crate::metal::memory::mmu) level: usize,
    pub(in crate::metal::memory::mmu) state: TurnLock<State<M>>,
}

impl<M: TableMaterial> TableStore<M> {
    pub const fn new(format: TableFormat) -> Self {
        Self::at_level(format, format.levels() - 1, None)
    }

    /// Supply permanent metadata for the given level and child capacity.
    pub fn for_level(
        format: TableFormat,
        level: usize,
        branches: &'static mut [TableBranch<M>],
    ) -> Option<Self> {
        if level >= format.levels()
            || format
                .table_page(level)
                .is_none_or(|shape| branches.len() > shape.entries)
            || (level == 0 && !branches.is_empty())
            || !branches.iter().all(TableBranch::is_empty)
        {
            return None;
        }
        Some(Self::at_level(format, level, Some(branches)))
    }

    const fn at_level(
        format: TableFormat,
        level: usize,
        branches: Option<&'static mut [TableBranch<M>]>,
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
        self.format.table_page(self.level).is_some_and(|shape| {
            physical.length() == shape.bytes
                && mapped.is_multiple_of(shape.alignment)
                && self.format.branch(physical.start()).is_some()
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
        state: &State<M>,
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
        apply: impl FnOnce(&mut Node<M>, &mut M::Turn<'_>) -> Result<R, TableError<M::Error>>,
    ) -> Result<R, TableError<M::Error>> {
        let cell = self.material_slot(id)?;
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("original TableStore");
        M::plan(cell, &mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell_locked) = M::together(cell, held, &self.state);
            self.check(state, id)?;
            apply(&mut state.node, &mut cell_locked)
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
                claims: [0; CLAIM_WORDS],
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
                page.material
                    .bytes(held)
                    .map_err(TableError::Material)?
                    .fill(mem::MaybeUninit::new(0));
                page.initialized = true;
            }
            Ok(())
        })
    }

    pub fn descriptor(
        &self,
        id: TableId,
        index: usize,
        mode: TurnMode,
    ) -> Result<u64, TableError<M::Error>> {
        self.with_node(id, mode, |node, held| {
            Ok(TablePage::<M>::read(node.entry(held, index)?))
        })
    }

    /// Construct a native supervisor-only leaf in this private table.
    /// The actual format must support the requested memory attributes.
    ///
    /// # Safety
    /// The caller must own or retain the actual mapped material and its
    /// matching attributes and rights through all subsequent native uses of
    /// the tree. The leaf cannot manufacture that authority from an address.
    pub unsafe fn map_leaf(
        &self,
        id: TableId,
        index: usize,
        physical: PhysicalAddress,
        access: LeafAccess,
        memory: Memory,
        mode: TurnMode,
    ) -> Result<(), TableError<M::Error>> {
        let leaf = self
            .format
            .leaf(physical, self.level, access, memory)
            .ok_or(TableError::Layout)?;
        self.with_node(id, mode, |node, held| {
            let entry = node.entry(held, index)?;
            if TablePage::<M>::read(entry) != 0 {
                return Err(TableError::Occupied);
            }
            TablePage::<M>::write(entry, leaf);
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
