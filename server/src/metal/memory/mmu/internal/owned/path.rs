//! Walk the original owned local tree, never a borrowed hardware path.

use limen_treaty::model::InternalAddress;

use super::{LocalRoot, TableError, TableId, TablePage, TableStore, translation::claim};
use crate::metal::memory::mmu::table::{Exposure, Node};
use crate::metal::{
    memory::mmu::treaty::descriptor::{LEVEL_BITS, PAGE_SHIFT},
    sync::treaty::TurnMode,
};

use crate::metal::memory::mmu::treaty::TableMaterial;

pub(super) struct Position<M: TableMaterial> {
    pub(super) store: &'static TableStore<M>,
    pub(super) id: TableId,
    pub(super) parent: Option<(TableId, usize)>,
}

impl<M: TableMaterial> Position<M> {
    pub(super) fn page(
        self,
        node: &mut Node<M>,
    ) -> Result<&mut TablePage<M>, TableError<M::Error>> {
        let Node::Admitted(page) = node else {
            return Err(TableError::State);
        };
        let exposed = match self.parent {
            None => matches!(page.exposure, Exposure::Local { .. }),
            Some((parent, index)) => page.exposure == Exposure::Child { parent, index },
        };
        if !page.initialized || !exposed {
            return Err(TableError::State);
        }
        Ok(page)
    }
}

pub(super) enum Path<M: TableMaterial> {
    Missing { parent: Position<M>, index: usize },
    Leaf(Position<M>),
}

impl<M: TableMaterial> LocalRoot<'_, '_, M> {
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

    /// The previous owned position is retained for empty-page pruning.
    /// This is the same checked hardware walk used by normal translation.
    pub(super) fn walk(
        &self,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<(Path<M>, Option<Position<M>>), TableError<M::Error>> {
        if self.installed().is_none() || self.has_pending_edit() {
            return Err(TableError::State);
        }
        let mut previous = None;
        let mut position = Position {
            store: self.table,
            id: self.id,
            parent: None,
        };
        for _ in 0..self.table.format.levels() {
            let table = position.store;
            let index = table
                .format
                .index(address, table.level)
                .ok_or(TableError::Layout)?;
            if table.level == 0 {
                return Ok((Path::Leaf(position), previous));
            }
            let branch = table.state.acquire(|state| {
                table.check(state, position.id)?;
                Ok::<_, TableError<M::Error>>(state.branch(index).map(|(_, branch)| branch))
            })??;
            let Some(branch) = branch else {
                return table.with_node(position.id, mode, |node, held| {
                    let page = position.page(node)?;
                    let word = page.live_entry(held, index)?;
                    if unsafe { word.read() } != 0 {
                        return Err(TableError::Scope);
                    }
                    Ok((
                        Path::Missing {
                            parent: position,
                            index,
                        },
                        previous,
                    ))
                });
            };
            if branch.detached
                || branch.child.level + 1 != table.level
                || branch.child.format != table.format
            {
                return Err(TableError::Scope);
            }
            let physical = branch.child.material(branch.id)?.1.start();
            table.with_node(position.id, mode, |node, held| {
                let page = position.page(node)?;
                let word = page.live_entry(held, index)?;
                let observed = unsafe { word.read() };
                if !table.format.matches_branch(physical, observed) {
                    return Err(TableError::Scope);
                }
                Ok(())
            })?;
            previous = Some(position);
            position = Position {
                store: branch.child,
                id: branch.id,
                parent: Some((position.id, index)),
            };
        }
        Err(TableError::State)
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
                        let word = page.live_entry(held, index)?;
                        if claim(page, index) || unsafe { word.read() } != 0 {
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

impl<M: TableMaterial> Copy for Position<M> {}
impl<M: TableMaterial> Clone for Position<M> {
    fn clone(&self) -> Self {
        *self
    }
}
