//! One original leaf in a quiescent, fully retained first-stage tree.
use super::{Access, FrozenTree, Sv39};
use crate::metal::{
    memory::mmu::{
        descriptor::LiveEntry,
        sv,
        table::{
            TableError, TableId,
            path::{self, Path, Position},
        },
        treaty::TableMaterial,
    },
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};
use limen_treaty::model::{ExternalAddress, PhysicalAddress};

/// An exclusive offline edit interval for the original retained tree.
pub struct IdleEdit<'a, M: TableMaterial>(&'a mut FrozenTree<M>);

/// Linear ownership of the exact descriptor through binding and withdrawal.
/// The frame and physical access must be kept by the original consumer.
#[must_use]
pub struct DeviceLeaf {
    root: TableId,
    table: TableId,
    address: ExternalAddress,
    descriptor: u64,
}

impl<M: TableMaterial> FrozenTree<M> {
    /// # Safety
    /// Settle all original devices, commands, caches and walks and exclude
    /// installations for this borrow. Keep the original table mappings valid.
    pub unsafe fn edit_idle(&mut self) -> IdleEdit<'_, M> {
        IdleEdit(self)
    }
}

impl<M: TableMaterial> IdleEdit<'_, M> {
    fn leaf(
        &self,
        address: ExternalAddress,
        mode: TurnMode,
    ) -> Result<(Position<M, Sv39>, usize), TableError<M::Error>> {
        let raw = address.get();
        if !raw.is_multiple_of(sv::PAGE_BYTES) || !sv::is_canonical(raw, 39) {
            return Err(TableError::Layout);
        }
        let indices =
            [0, 1, 2].map(|level| sv::index(raw, sv::level_size(level).expect("Sv39 level")));
        let tree = &*self.0;
        let (path, _) = unsafe { path::walk(tree.table, tree.id(), &indices, mode) }?;
        match path {
            Path::Leaf(position) => Ok((position, indices[0])),
            Path::Missing { .. } => Err(TableError::Scope),
        }
    }

    /// Discover the original frozen leaf position for joint admission. The
    /// exclusive editor keeps the ancestor path stable through publication.
    pub(crate) fn prepare_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalAddress,
        access: Access,
        mode: TurnMode,
    ) -> Result<PreparedPage<'_, M>, TableError<M::Error>> {
        let descriptor = self
            .0
            .format()
            .leaf_entry(physical, access)
            .map_err(|_| TableError::Layout)?;
        let (position, index) = self.leaf(address, mode)?;
        let material = position.store.material_slot(position.id)?;
        Ok(PreparedPage {
            position,
            material,
            index,
            receipt: DeviceLeaf {
                root: self.0.id(),
                table: position.id,
                address,
                descriptor,
            },
            exclusive: core::marker::PhantomData,
        })
    }

    /// Install one data page in a prepaid, already linked leaf table.
    ///
    /// # Safety
    /// Authorize and retain the original frame and DMA visibility for every
    /// subsequent installation and access through its complete retirement.
    pub unsafe fn map_page(
        &mut self,
        address: ExternalAddress,
        physical: PhysicalAddress,
        access: Access,
        mode: TurnMode,
    ) -> Result<DeviceLeaf, TableError<M::Error>> {
        let prepared = self.prepare_page(address, physical, access, mode)?;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        prepared.plan(&mut plan);
        plan.acquire(mode, |held| {
            let checked = prepared.check(held)?;
            Ok(unsafe { checked.publish(held) })
        })?
    }

    /// Remove only the original leaf. Rejection returns the same obligation.
    pub fn unmap_page(
        &mut self,
        leaf: DeviceLeaf,
        mode: TurnMode,
    ) -> Result<(), (DeviceLeaf, TableError<M::Error>)> {
        let remove = || {
            if leaf.root != self.0.id() {
                return Err(TableError::Scope);
            }
            let (position, index) = self.leaf(leaf.address, mode)?;
            if position.id != leaf.table {
                return Err(TableError::Scope);
            }
            remove_entry(position, index, leaf.descriptor, mode)
        };
        remove().map_err(|error| (leaf, error))
    }
}

/// A paid position in the original path. It cannot outlive the exclusive
/// offline editor. No descriptor has changed and no frame has been exposed.
pub(crate) struct PreparedPage<'a, M: TableMaterial> {
    position: Position<M, Sv39>,
    material: &'static M::Slot,
    index: usize,
    receipt: DeviceLeaf,
    exclusive: core::marker::PhantomData<&'a mut FrozenTree<M>>,
}

impl<M: TableMaterial> PreparedPage<'_, M> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.position.store.plan_publication(plan);
        M::plan(self.material, plan);
    }

    fn empty_entry(&self, held: &mut TurnAccess<'_>) -> Result<LiveEntry, TableError<M::Error>> {
        let store = self.position.store;
        let (state, mut material) = M::together(self.material, held, &store.state);
        store.check(state, self.position.id)?;
        let page = self.position.page(&mut state.node)?;
        let bytes = unsafe { page.material.live(&mut material) }.map_err(TableError::Material)?;
        let entry = LiveEntry::locate(bytes, self.index).ok_or(TableError::Layout)?;
        if unsafe { entry.read() } != 0 {
            return Err(TableError::Occupied);
        }
        Ok(entry)
    }

    pub(crate) fn check<'turn>(
        self,
        held: &mut TurnAccess<'turn>,
    ) -> Result<CheckedPage<'turn>, TableError<M::Error>> {
        let entry = self.empty_entry(held)?;
        Ok(CheckedPage {
            entry,
            receipt: self.receipt,
            turn: core::marker::PhantomData,
        })
    }
}

/// The live entry belongs to a page pinned through the original joint Turn.
pub(crate) struct CheckedPage<'turn> {
    entry: LiveEntry,
    receipt: DeviceLeaf,
    turn: core::marker::PhantomData<&'turn ()>,
}
impl<'turn> CheckedPage<'turn> {
    /// # Safety
    /// Publish in the same original protected Turn. Retain the exact data
    /// frame and authorize all sources before installation.
    pub(crate) unsafe fn publish(self, _held: &mut TurnAccess<'turn>) -> DeviceLeaf {
        unsafe { self.entry.write(self.receipt.descriptor) };
        self.receipt
    }
}

fn remove_entry<M: TableMaterial>(
    position: Position<M, Sv39>,
    index: usize,
    expected: u64,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    position.store.with_node(position.id, mode, |node, held| {
        let page = position.page(node)?;
        let bytes = unsafe { page.material.live(held) }.map_err(TableError::Material)?;
        let entry = LiveEntry::locate(bytes, index).ok_or(TableError::Layout)?;
        if unsafe { entry.read() } != expected {
            return Err(TableError::Scope);
        }
        unsafe { entry.write(0) };
        Ok(())
    })
}
