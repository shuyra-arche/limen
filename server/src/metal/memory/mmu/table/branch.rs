//! A branch retains the exact initialized page that its descriptor reaches.

use super::{Exposure, Node, State, TableError, TableId, TableStore};
use crate::metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace};

use crate::metal::memory::mmu::treaty::{TableFormat, TableMaterial};

pub(in crate::metal::memory::mmu) struct Branch<M: TableMaterial, F: TableFormat> {
    pub(in crate::metal::memory::mmu) index: usize,
    pub(in crate::metal::memory::mmu) child: &'static TableStore<M, F>,
    pub(in crate::metal::memory::mmu) id: TableId,
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) detached: bool,
}

/// Prepaid custody for one actual child, held by its original parent.
pub struct TableBranch<M: TableMaterial, F: TableFormat>(Option<Branch<M, F>>);

impl<M: TableMaterial, F: TableFormat> TableBranch<M, F> {
    pub const EMPTY: Self = Self(None);

    pub(in crate::metal::memory::mmu) fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl<M: TableMaterial, F: TableFormat> State<M, F> {
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) fn first_branch(&self) -> Option<Branch<M, F>> {
        self.branches.as_deref()?.iter().find_map(|slot| slot.0)
    }

    pub(in crate::metal::memory::mmu) fn branch(
        &self,
        index: usize,
    ) -> Option<(usize, Branch<M, F>)> {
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

    pub(in crate::metal::memory::mmu) fn reserve_branch(
        &self,
        index: usize,
        other_slot: Option<usize>,
    ) -> Result<usize, TableError<M::Error>> {
        if self.branch(index).is_some() {
            return Err(TableError::Occupied);
        }
        self.branches
            .as_deref()
            .and_then(|slots| {
                slots.iter().enumerate().find_map(|(position, slot)| {
                    (slot.is_empty() && other_slot != Some(position)).then_some(position)
                })
            })
            .ok_or(TableError::Exhausted)
    }

    pub(in crate::metal::memory::mmu) fn retained_branch(
        &self,
        expected: Branch<M, F>,
    ) -> Result<usize, TableError<M::Error>> {
        let (slot, actual) = self.branch(expected.index).ok_or(TableError::State)?;
        if actual.id != expected.id || !core::ptr::eq(actual.child, expected.child) {
            return Err(TableError::Scope);
        }
        #[cfg(limen_cooperative)]
        if actual.detached != expected.detached {
            return Err(TableError::Scope);
        }
        Ok(slot)
    }

    pub(in crate::metal::memory::mmu) fn set_branch(
        &mut self,
        position: usize,
        branch: Option<Branch<M, F>>,
    ) {
        self.branches
            .as_deref_mut()
            .expect("prepaid branch custody")[position]
            .0 = branch;
    }
}

impl<M: TableMaterial, F: TableFormat> TableStore<M, F> {
    pub(super) fn has_entry(&self, index: usize) -> bool {
        self.format
            .layout(self.level)
            .is_some_and(|layout| index < layout.entries)
    }

    pub(in crate::metal::memory::mmu) fn can_parent(&self, index: usize, child: &Self) -> bool {
        child.level.checked_add(1) == Some(self.level)
            && self.format == child.format
            && self.has_entry(index)
    }

    pub(in crate::metal::memory::mmu) fn with_branch<R>(
        &self,
        id: TableId,
        branch: Branch<M, F>,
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
        child: &'static TableStore<M, F>,
        child_id: TableId,
        mode: TurnMode,
    ) -> Result<(), TableError<M::Error>> {
        if !self.can_parent(index, child) {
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
            if unsafe {
                F::read_private(
                    parent
                        .node
                        .entry(&mut cell, self.format, self.level, index)?,
                )
            } != self.format.empty(self.level)
            {
                return Err(TableError::Occupied);
            }
            let position = parent.reserve_branch(index, None)?;
            drop(cell);
            let (stored_child, mut cell) = M::together(child_slot, held, &child.state);
            let page = stored_child.node.private()?;
            let encoded = self
                .format
                .branch(self.level, page.physical().start())
                .ok_or(TableError::Layout)?;
            page.material
                .freeze(&mut cell)
                .map_err(TableError::Material)?;
            page.exposure = Exposure::Child { parent: id, index };
            drop(cell);

            let (parent, mut cell) = M::together(parent_slot, held, &self.state);
            let page = parent.node.private().expect("validated private parent");
            self.format.publish_private(
                page.entry(&mut cell, self.format, self.level, index)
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
            let position = parent.retained_branch(branch)?;
            // Access to these bytes requires that the original parent is offline.
            let encoded = unsafe {
                F::read_private(
                    parent
                        .node
                        .entry(&mut cell, self.format, self.level, index)?,
                )
            };
            drop(cell);
            let (stored_child, mut cell) = M::together(child_slot, held, &child.state);
            let Node::Admitted(page) = &mut stored_child.node else {
                return Err(TableError::State);
            };
            if page.exposure != (Exposure::Child { parent: id, index })
                || !self
                    .format
                    .matches_branch(self.level, page.physical().start(), encoded)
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
            self.format.publish_private(
                page.entry(&mut cell, self.format, self.level, index)
                    .expect("validated branch entry"),
                self.format.empty(self.level),
            );
            page.children -= 1;
            parent.set_branch(position, None);
            Ok(branch.id)
        })
    }
}

impl<M: TableMaterial, F: TableFormat> Copy for Branch<M, F> {}
impl<M: TableMaterial, F: TableFormat> Clone for Branch<M, F> {
    fn clone(&self) -> Self {
        *self
    }
}
