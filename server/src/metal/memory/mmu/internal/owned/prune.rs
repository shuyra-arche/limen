//! Break and retire an actual empty table without withdrawing the local root.

use limen_treaty::model::InternalAddress;

use super::{
    LocalRoot, TableError, TableId,
    path::{Path, Position},
};
use crate::metal::memory::mmu::{
    table::{Exposure, TablePage, branch::Branch, retirement::TableProgress},
    treaty::descriptor::TABLE_ENTRIES,
};
use crate::metal::sync::treaty::TurnMode;

use crate::metal::memory::mmu::treaty::TableMaterial;

#[derive(Clone, Copy)]
enum Phase {
    Breaking,
    Detached,
    Returning,
}

/// The exact original branch remains discoverable from its live parent
/// until the already prepaid source Return is fully acknowledged.
pub(super) struct Pruning<M: TableMaterial> {
    parent: Position<M>,
    exposure: Exposure,
    branch: Branch<M>,
    phase: Phase,
}

fn empty<M: TableMaterial>(
    page: &TablePage<M>,
    held: &mut M::Turn<'_>,
) -> Result<bool, TableError<M::Error>> {
    if page.children != 0 || page.claims.iter().any(|&bits| bits != 0) {
        return Ok(false);
    }
    for index in 0..TABLE_ENTRIES {
        let word = page.live_entry(held, index)?;
        if unsafe { word.read() } != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

impl<M: TableMaterial> LocalRoot<'_, '_, M> {
    pub(crate) fn has_pending_prune(&self) -> bool {
        self.pruning.is_some()
    }

    pub(crate) fn has_pending_edit(&self) -> bool {
        self.has_pending_supply() || self.has_pending_prune()
    }

    /// Break the parent descriptor of one empty table. The root itself is
    /// never a candidate; repeated calls can prune now-empty ancestors.
    /// No branch slot or table identity is released by this operation.
    ///
    /// # Safety
    /// Keep the original exclusive native context and all working table
    /// mappings live. The path cannot be needed for execution continuity.
    pub unsafe fn begin_prune(
        &mut self,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<Option<TableId>, TableError<M::Error>> {
        let (path, previous) = self.walk(address, mode)?;
        let child = match path {
            Path::Missing { parent, .. } => parent,
            Path::Leaf(position) => position,
        };
        let Some(parent) = previous else {
            return Ok(None);
        };
        let (parent_id, index) = child.parent.ok_or(TableError::Scope)?;
        if parent.id != parent_id {
            return Err(TableError::Scope);
        }
        let table = parent.store;
        let branch = table.state.acquire(|state| {
            table.check(state, parent.id)?;
            let branch = state.branch(index).ok_or(TableError::State)?.1;
            if branch.detached || branch.id != child.id || !core::ptr::eq(branch.child, child.store)
            {
                return Err(TableError::Scope);
            }
            Ok(branch)
        })??;
        table.with_branch(parent.id, branch, mode, |held, parent_slot, child_slot| {
            let (state, mut locked) = M::together(parent_slot, held, &table.state);
            let (slot, original) = state.branch(index).ok_or(TableError::State)?;
            if original.id != child.id
                || original.detached
                || !core::ptr::eq(original.child, child.store)
            {
                return Err(TableError::Scope);
            }
            let page = parent.page(&mut state.node)?;
            if page.children == 0 {
                return Err(TableError::State);
            }
            let exposure = page.exposure;
            let word = page.live_entry(&mut locked, index)?;
            let observed = unsafe { word.read() };
            drop(locked);

            let (state, mut locked) = M::together(child_slot, held, &child.store.state);
            if state.first_branch().is_some() {
                return Ok(None);
            }
            let page = child.page(&mut state.node)?;
            if !table
                .format
                .matches_branch(page.physical().start(), observed)
            {
                return Err(TableError::State);
            }
            if !empty(page, &mut locked)? {
                return Ok(None);
            }
            drop(locked);

            // Retain the exact detached position before the first native
            // effect. The child's original hardware-visible material remains retained.
            let branch = Branch {
                detached: true,
                ..branch
            };
            self.pruning = Some(Pruning {
                parent,
                exposure,
                branch,
                phase: Phase::Breaking,
            });
            let (state, _) = M::together(parent_slot, held, &table.state);
            state.set_branch(slot, Some(branch));
            unsafe { word.write(0) };
            Ok(Some(child.id))
        })
    }

    /// Advance one original non-leaf retirement step. Whole-tree native
    /// synchronization must complete before thaw, and source refund must
    /// settle before the exact detached parent position can be reused.
    ///
    /// # Safety
    /// Keep the exclusive local context and actual table storage live.
    pub unsafe fn advance_prune(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        let Some(pruning) = self.pruning else {
            return Ok(TableProgress::Complete);
        };
        if self.installed().is_none() {
            return Err(TableError::State);
        }
        let Pruning {
            parent,
            exposure,
            branch,
            phase,
        } = pruning;
        match phase {
            Phase::Breaking => {
                unsafe { self.control.synchronize_tree(self.next) }.map_err(TableError::Switch)?;
                parent.store.with_branch(
                    parent.id,
                    branch,
                    mode,
                    |held, parent_slot, child_slot| {
                        let (state, mut locked) =
                            M::together(parent_slot, held, &parent.store.state);
                        let original = state.branch(branch.index).ok_or(TableError::State)?.1;
                        if original.id != branch.id
                            || !original.detached
                            || !core::ptr::eq(original.child, branch.child)
                        {
                            return Err(TableError::Scope);
                        }
                        let page = parent.page(&mut state.node)?;
                        if page.exposure != exposure {
                            return Err(TableError::State);
                        }
                        let word = page.live_entry(&mut locked, branch.index)?;
                        if unsafe { word.read() } != 0 {
                            return Err(TableError::State);
                        }
                        drop(locked);
                        let (state, mut locked) =
                            M::together(child_slot, held, &branch.child.state);
                        if state.first_branch().is_some() {
                            return Err(TableError::State);
                        }
                        let child = Position {
                            store: branch.child,
                            id: branch.id,
                            parent: Some((parent.id, branch.index)),
                        };
                        let page = child.page(&mut state.node)?;
                        if !empty(page, &mut locked)? {
                            return Err(TableError::State);
                        }
                        // The original non-leaf path is gone and native
                        // completion excludes old traversal of this page.
                        unsafe { page.material.thaw(&mut locked) }.map_err(TableError::Material)?;
                        page.exposure = Exposure::Retiring(self.id);
                        Ok(())
                    },
                )?;
                self.pruning.as_mut().expect("original Break").phase = Phase::Detached;
            }
            Phase::Detached => {
                self.retirement
                    .begin_pruned(parent.store, parent.id, exposure, branch, mode)?;
                self.pruning.as_mut().expect("original detached page").phase = Phase::Returning;
            }
            Phase::Returning => {
                if self.retirement.advance_return(mode)? == TableProgress::Complete {
                    self.pruning = None;
                    return Ok(TableProgress::Complete);
                }
            }
        }
        Ok(TableProgress::Pending)
    }
}

impl<M: TableMaterial> Copy for Pruning<M> {}
impl<M: TableMaterial> Clone for Pruning<M> {
    fn clone(&self) -> Self {
        *self
    }
}
