//! Explicit User leaves for a privately prepared Sv39 root.

use super::super::{InternalFormat, OwnedTable, descriptor::PAGE_BYTES, table::install_private};
use crate::metal::{
    memory::mmu::{
        table::{TableError, TableId},
        treaty::{LeafAccess, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{ByteLength, PhysicalAddress, PhysicalRange};

/// Construct a User leaf in the original private level-zero page table.
///
/// # Safety
/// The trusted root owner holds a Normal RAM page and its exact permission,
/// links the table only at its authorized User address, and keeps the page
/// and original mapping obligation through native retirement. Neither the
/// encoded PTE nor a physical range supplies that authority by itself.
pub unsafe fn map_user_page<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    owned: PhysicalRange,
    physical: PhysicalAddress,
    access: LeafAccess,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    let InternalFormat::Riscv64(format) = table.format else {
        return Err(TableError::Layout);
    };
    let page = physical
        .range(ByteLength::new(PAGE_BYTES))
        .ok_or(TableError::Layout)?;
    if table.level != 0 || !owned.covers(page) {
        return Err(TableError::Layout);
    }
    let leaf = format
        .user_page(physical, access)
        .ok_or(TableError::Layout)?;
    install_private(table, id, index, leaf, mode)
}
