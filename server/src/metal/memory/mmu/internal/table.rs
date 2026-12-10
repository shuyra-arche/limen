//! Private leaf editing and descriptor access for the original CPU tables.

use super::{InternalFormat, descriptor};
use crate::metal::{
    memory::mmu::{
        table::{TableBranch, TableError, TableId, TableStore},
        treaty::{LeafAccess, Memory, Privilege, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::PhysicalAddress;

pub type OwnedTable<M> = TableStore<M, InternalFormat>;
pub type OwnedBranch<M> = TableBranch<M, InternalFormat>;
pub(super) type TablePage<M> = crate::metal::memory::mmu::table::TablePage<M, InternalFormat>;

pub(super) fn private_entry<'held, M: TableMaterial>(
    page: &TablePage<M>,
    held: &'held mut M::Turn<'_>,
    index: usize,
) -> Result<&'held mut descriptor::Descriptor, TableError<M::Error>> {
    let bytes = page.material.bytes(held).map_err(TableError::Material)?;
    descriptor::entries(bytes)
        .and_then(|entries| entries.get_mut(index))
        .ok_or(TableError::Layout)
}

pub(super) fn live_entry<M: TableMaterial>(
    page: &TablePage<M>,
    held: &mut M::Turn<'_>,
    index: usize,
) -> Result<descriptor::LiveEntry, TableError<M::Error>> {
    // The original accepted Cell mapping remains resident under its Turn.
    let bytes = unsafe { page.material.live(held) }.map_err(TableError::Material)?;
    descriptor::LiveEntry::locate(bytes, index).ok_or(TableError::Layout)
}

/// Read an entry only while its original table is initialized and private.
pub fn read_private<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    mode: TurnMode,
) -> Result<u64, TableError<M::Error>> {
    table.with_node(id, mode, |node, held| {
        let entry = private_entry(node.private()?, held, index)?;
        Ok(unsafe { descriptor::decode(entry) })
    })
}

/// Construct a native supervisor-only leaf in this private CPU table.
///
/// # Safety
/// The caller keeps the mapped material, attributes and rights valid through
/// all later native use. Encoding a physical address establishes no authority.
pub unsafe fn map_leaf<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    physical: PhysicalAddress,
    access: LeafAccess,
    memory: Memory,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    let leaf = table
        .format
        .leaf(physical, table.level, access, memory)
        .ok_or(TableError::Layout)?;
    install_private(table, id, index, leaf, mode)
}

/// Construct an explicit normal User leaf in a privately prepared IA-32e tree.
///
/// # Safety
/// The caller owns the page, its exact permissions and its authorized User
/// address. The page and its mapping must remain valid through native use.
pub unsafe fn map_user_leaf<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    physical: PhysicalAddress,
    access: LeafAccess,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    let InternalFormat::X86_64(format) = table.format else {
        return Err(TableError::Layout);
    };
    if table.level != 0 || !format.admits_user() {
        return Err(TableError::Layout);
    }
    let leaf = format
        .leaf(physical, 0, Privilege::User, access, Memory::Normal)
        .ok_or(TableError::Layout)?;
    install_private(table, id, index, leaf, mode)
}

pub(super) fn install_private<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    leaf: u64,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    table.with_node(id, mode, |node, held| {
        let entry = private_entry(node.private()?, held, index)?;
        if unsafe { descriptor::decode(entry) } != 0 {
            return Err(TableError::Occupied);
        }
        descriptor::encode(entry, leaf);
        Ok(())
    })
}
