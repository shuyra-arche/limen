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
    sync::treaty::TurnMode,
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
        let descriptor = self
            .0
            .format()
            .leaf_entry(physical, access)
            .map_err(|_| TableError::Layout)?;
        let (position, index) = self.leaf(address, mode)?;
        replace(position, index, 0, descriptor, mode)?;
        Ok(DeviceLeaf {
            root: self.0.id(),
            table: position.id,
            address,
            descriptor,
        })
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
            replace(position, index, leaf.descriptor, 0, mode)
        };
        remove().map_err(|error| (leaf, error))
    }
}

fn replace<M: TableMaterial>(
    position: Position<M, Sv39>,
    index: usize,
    expected: u64,
    replacement: u64,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    position.store.with_node(position.id, mode, |node, held| {
        let page = position.page(node)?;
        let bytes = unsafe { page.material.live(held) }.map_err(TableError::Material)?;
        let entry = LiveEntry::locate(bytes, index).ok_or(TableError::Layout)?;
        if unsafe { entry.read() } != expected {
            return Err(if expected == 0 {
                TableError::Occupied
            } else {
                TableError::Scope
            });
        }
        unsafe { entry.write(replacement) };
        Ok(())
    })
}
