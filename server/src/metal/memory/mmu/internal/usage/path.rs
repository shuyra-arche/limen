//! Qualify CPU addresses before walking the original owned table tree.

use super::{TableError, Usage};
use crate::metal::{
    memory::mmu::{
        internal::{
            InternalFormat,
            descriptor::{LEVEL_BITS, PAGE_SHIFT},
        },
        table::path,
        treaty::TableMaterial,
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::InternalAddress;

pub(super) type Position<M> = path::Position<M, InternalFormat>;
pub(super) type Path<M> = path::Path<M, InternalFormat>;

impl<M: TableMaterial> Usage<'_, '_, M> {
    /// Inspect the exact owned branch and descriptor at every level. An
    /// invalid descriptor is a usable hole only when no original child
    /// occupies that entry. A nonzero descriptor without an owned branch
    /// may be a borrowed firmware path or a large leaf; reject it.
    pub(super) fn path(
        &self,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<Path<M>, TableError<M::Error>> {
        self.walk(address, mode).map(|(path, _)| path)
    }

    /// Keep the previous owned position for structural pruning.
    pub(super) fn walk(
        &self,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<(Path<M>, Option<Position<M>>), TableError<M::Error>> {
        if self.installed().is_none() || self.has_pending_edit() {
            return Err(TableError::State);
        }
        let top = self.tree.root.table.level;
        let indices = self
            .tree
            .root
            .table
            .format
            .indices(address, top)
            .ok_or(TableError::Layout)?;
        // Usage retains the exact installed root and exclusive edits.
        unsafe {
            path::walk(
                self.tree.root.table,
                self.tree.root.id(),
                &indices[..=top],
                mode,
            )
        }
    }

    /// Read the actual base-page descriptor from this confirmed owned path,
    /// not from a raw root address or obsolete software layout.
    #[cfg(all(limen_target, target_arch = "riscv64"))]
    pub(in crate::metal::memory::mmu::internal) fn read_base_leaf(
        &self,
        address: InternalAddress,
        initial: bool,
        mode: TurnMode,
    ) -> Result<u64, TableError<M::Error>> {
        let Path::Leaf(position) = self.path(address, mode)? else {
            return Err(TableError::Scope);
        };
        let index = position
            .store
            .format
            .index(address, 0)
            .ok_or(TableError::Layout)?;
        position.store.with_node(position.id, mode, |node, held| {
            use crate::metal::memory::mmu::treaty::TableFormat;
            let page = position.page(node)?;
            // A live edit requires an issued Translation. Such an
            // issuance can claim only an empty leaf, not an initial one.
            if initial && position.store.format.claimed(&page.claims, index) {
                return Err(TableError::Scope);
            }
            let word = super::super::table::live_entry(page, held, index)?;
            Ok(unsafe { word.read() })
        })
    }

    /// Accept a range contained in one exact empty non-leaf entry, or a
    /// bounded interval of a real owned leaf table. The root owner has
    /// exclusive control of subsequent structural edits.
    pub(super) fn vacant_range(
        &self,
        first: InternalAddress,
        last: InternalAddress,
        mode: TurnMode,
    ) -> Result<bool, TableError<M::Error>> {
        if self.vacant_interval(first, last, mode)? {
            return Ok(true);
        }
        // A bounded ordinary mapping may straddle two adjacent leaf
        // tables. Check each side using the actual owned walk.
        if (first.get() >> (PAGE_SHIFT + LEVEL_BITS)).checked_add(1)
            != Some(last.get() >> (PAGE_SHIFT + LEVEL_BITS))
        {
            return Ok(false);
        }
        let boundary = last.get() & !((1 << (PAGE_SHIFT + LEVEL_BITS)) - 1);
        Ok(
            self.vacant_interval(first, InternalAddress::new(boundary - 1), mode)?
                && self.vacant_interval(InternalAddress::new(boundary), last, mode)?,
        )
    }

    fn vacant_interval(
        &self,
        first: InternalAddress,
        last: InternalAddress,
        mode: TurnMode,
    ) -> Result<bool, TableError<M::Error>> {
        match self.path(first, mode) {
            Ok(Path::Missing { parent, .. }) => {
                let shift = PAGE_SHIFT + LEVEL_BITS * parent.store.level as u32;
                Ok(first.get() >> shift == last.get() >> shift)
            }
            Ok(Path::Leaf(position)) => {
                if first.get() >> (PAGE_SHIFT + LEVEL_BITS)
                    != last.get() >> (PAGE_SHIFT + LEVEL_BITS)
                {
                    return Ok(false);
                }
                let start = position
                    .store
                    .format
                    .index(first, 0)
                    .ok_or(TableError::Layout)?;
                let end = position
                    .store
                    .format
                    .index(last, 0)
                    .ok_or(TableError::Layout)?;
                position.store.with_node(position.id, mode, |node, held| {
                    let page = position.page(node)?;
                    for index in start..=end {
                        if !page.vacant_live(held, position.store.format, 0, index)? {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                })
            }
            Err(TableError::Layout | TableError::Scope) => Ok(false),
            Err(error) => Err(error),
        }
    }
}
