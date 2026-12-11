//! Device page tables with their original physical material and native binding.

use crate::metal::{
    memory::mmu::{
        descriptor,
        table::{TableError, TableId, TableStore},
        treaty::{TableFormat, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::PhysicalAddress;
pub use metal::memory::mmu::device::{Format, LeafAccess};

/// Place a non-executable, unprivileged device leaf in a private 4 KiB table.
///
/// # Safety
/// Retain the original frame, its access and its DMA visibility for every
/// device use until the original requests and native translations retire.
pub unsafe fn map_leaf<M: TableMaterial, F: Format>(
    table: &TableStore<M, F>,
    id: TableId,
    index: usize,
    physical: PhysicalAddress,
    access: impl Into<LeafAccess>,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    if table.level != 0 {
        return Err(TableError::Layout);
    }
    let leaf = table
        .format
        .leaf_word(physical.get(), access.into())
        .ok_or(TableError::Layout)?;
    table.with_node(id, mode, |node, held| {
        let entry = node
            .private()?
            .entry(held, table.format, table.level, index)?;
        if unsafe { descriptor::decode(entry) } != 0 {
            return Err(TableError::Occupied);
        }
        table.format.publish_private(entry, leaf);
        Ok(())
    })
}

mod root;
pub use crate::metal::memory::mmu::table::{Retirement, Root};
