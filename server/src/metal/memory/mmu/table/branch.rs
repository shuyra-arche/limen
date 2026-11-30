//! A branch retains the exact initialized page that its descriptor reaches.

use super::{Exposure, Node, State, TableError, TableId, TablePage, TableStore};
use crate::metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace};

use crate::metal::memory::mmu::treaty::TableMaterial;

pub(in crate::metal::memory::mmu) struct Branch<M: TableMaterial> {
    pub(in crate::metal::memory::mmu) index: usize,
    pub(in crate::metal::memory::mmu) child: &'static TableStore<M>,
    pub(in crate::metal::memory::mmu) id: TableId,
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) detached: bool,
}

/// Prepaid custody for one actual child, held by its original parent.
pub struct TableBranch<M: TableMaterial>(Option<Branch<M>>);

impl<M: TableMaterial> TableBranch<M> {
    pub const EMPTY: Self = Self(None);

    pub(in crate::metal::memory::mmu) fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl<M: TableMaterial> State<M> {
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) fn first_branch(&self) -> Option<Branch<M>> {
        self.branches.as_deref()?.iter().find_map(|slot| slot.0)
    }

    pub(in crate::metal::memory::mmu) fn branch(&self, index: usize) -> Option<(usize, Branch<M>)> {
        self.branches
            .as_deref()?
            .iter()
            .enumerate()
            .find_map(|(position, slot)| {
                slot.0
                    .filter(|branch| branch.index == index)
                    .map(|branch| (position, branch))
            })
    }

    pub(in crate::metal::memory::mmu) fn free_branch(&self) -> Option<usize> {
        self.branches
            .as_deref()?
            .iter()
            .position(|slot| slot.0.is_none())
    }

    pub(in crate::metal::memory::mmu) fn set_branch(
        &mut self,
        position: usize,
        branch: Option<Branch<M>>,
    ) {
        self.branches
            .as_deref_mut()
            .expect("prepaid branch custody")[position]
            .0 = branch;
    }
}

impl<M: TableMaterial> TableStore<M> {
    pub(in crate::metal::memory::mmu) fn with_branch<R>(
        &self,
        id: TableId,
        branch: Branch<M>,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, &M::Slot, &M::Slot) -> Result<R, TableError<M::Error>>,
    ) -> Result<R, TableError<M::Error>> {
        let Branch {
            child,
            id: child_id,
            ..
        } = branch;
        let parent_slot = self.material_slot(id)?;
        let child_slot = child.material_slot(child_id)?;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("parent metadata");
        plan.insert(&child.state).expect("child metadata");
        M::plan(parent_slot, &mut plan);
        M::plan(child_slot, &mut plan);
        plan.acquire(mode, |held| {
            self.check(held.access(&self.state).expect("parent metadata"), id)?;
            child.check(held.access(&child.state).expect("child metadata"), child_id)?;
            apply(held, parent_slot, child_slot)
        })?
    }

    /// Publish a native branch and retain the exact initialized child together.
    pub fn link_child(
        &self,
        id: TableId,
        index: usize,
        child: &'static TableStore<M>,
        child_id: TableId,
        mode: TurnMode,
    ) -> Result<(), TableError<M::Error>> {
        if self
            .format
            .table_page(self.level)
            .is_none_or(|shape| index >= shape.entries)
            || self.level != child.level + 1
            || self.format != child.format
        {
            return Err(TableError::Layout);
        }
        let branch = Branch {
            index,
            child,
            id: child_id,
            #[cfg(limen_cooperative)]
            detached: false,
        };
        self.with_branch(id, branch, mode, |held, parent_slot, child_slot| {
            let (parent, mut cell) = M::together(parent_slot, held, &self.state);
            if TablePage::<M>::read(parent.node.entry(&mut cell, index)?) != 0 {
                return Err(TableError::Occupied);
            }
            let position = parent.free_branch().ok_or(TableError::Exhausted)?;
            drop(cell);
            let (stored_child, mut cell) = M::together(child_slot, held, &child.state);
            let page = stored_child.node.private()?;
            let encoded = self
                .format
                .branch(page.physical().start())
                .ok_or(TableError::Layout)?;
            page.material
                .freeze(&mut cell)
                .map_err(TableError::Material)?;
            page.exposure = Exposure::Child { parent: id, index };
            drop(cell);

            let (parent, mut cell) = M::together(parent_slot, held, &self.state);
            let page = parent.node.private().expect("validated private parent");
            TablePage::<M>::write(
                page.entry(&mut cell, index)
                    .expect("validated branch entry"),
                encoded,
            );
            page.children += 1;
            parent.set_branch(position, Some(branch));
            Ok(())
        })
    }

    /// Remove a branch from an unreachable parent and reopen its exact child.
    pub fn unlink_child(
        &self,
        id: TableId,
        index: usize,
        mode: TurnMode,
    ) -> Result<TableId, TableError<M::Error>> {
        let branch = self.state.acquire(|state| {
            self.check(state, id)?;
            state
                .branch(index)
                .map(|(_, branch)| branch)
                .ok_or(TableError::State)
        })??;
        let child = branch.child;
        self.with_branch(id, branch, mode, |held, parent_slot, child_slot| {
            let (parent, mut cell) = M::together(parent_slot, held, &self.state);
            let (position, retained) = parent.branch(index).ok_or(TableError::State)?;
            if retained.id != branch.id {
                return Err(TableError::Scope);
            }
            // Access to these bytes requires that the original parent is offline.
            let encoded = TablePage::<M>::read(parent.node.entry(&mut cell, index)?);
            drop(cell);
            let (stored_child, mut cell) = M::together(child_slot, held, &child.state);
            let Node::Admitted(page) = &mut stored_child.node else {
                return Err(TableError::State);
            };
            if page.exposure != (Exposure::Child { parent: id, index })
                || !self.format.matches_branch(page.physical().start(), encoded)
            {
                return Err(TableError::State);
            }
            // Both owners are locked. The inaccessible parent is the only
            // possible hardware path to the child, and cannot be installed.
            unsafe { page.material.thaw(&mut cell) }.map_err(TableError::Material)?;
            page.exposure = Exposure::Private;
            drop(cell);
            let (parent, mut cell) = M::together(parent_slot, held, &self.state);
            let page = parent.node.private().expect("validated private parent");
            TablePage::<M>::write(
                page.entry(&mut cell, index)
                    .expect("validated branch entry"),
                0,
            );
            page.children -= 1;
            parent.set_branch(position, None);
            Ok(branch.id)
        })
    }
}

impl<M: TableMaterial> Copy for Branch<M> {}
impl<M: TableMaterial> Clone for Branch<M> {
    fn clone(&self) -> Self {
        *self
    }
}
