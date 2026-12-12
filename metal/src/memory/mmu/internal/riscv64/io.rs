//! Supervisor control pages whose physical memory attributes already select I/O.
use super::super::{InternalFormat, OwnedTable, descriptor::PAGE_BYTES, table::install_private};
use crate::memory::mmu::{
    table::{TableError, TableId},
    treaty::{LeafAccess, TableMaterial},
};
use crate::model::{ByteLength, PhysicalAddress, PhysicalRange};

/// Map one complete non-executable control page inside the original window.
/// PBMT remains zero, selecting the platform's physical memory attributes.
///
/// # Safety
/// The caller must own the actual device window and verify that the platform
/// PMAs select the required I/O behavior throughout this page. Retain that
/// qualification, access rights and all mapping obligations through native
/// retirement. Use the register protocol and required device ordering.
pub unsafe fn map_io_page<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    window: PhysicalRange,
    physical: PhysicalAddress,
    access: LeafAccess,
    mode: M::Mode,
) -> Result<(), TableError<M::Error>> {
    let InternalFormat::Riscv64(_) = table.format else {
        return Err(TableError::Layout);
    };
    let page = physical
        .range(ByteLength::new(PAGE_BYTES))
        .ok_or(TableError::Layout)?;
    if table.level != 0 || access == LeafAccess::ReadExecute || !window.covers(page) {
        return Err(TableError::Layout);
    }
    let leaf = table
        .format
        .leaf(
            physical,
            0,
            access,
            crate::memory::mmu::treaty::Memory::Normal,
        )
        .ok_or(TableError::Layout)?;
    install_private(table, id, index, leaf, mode)
}
