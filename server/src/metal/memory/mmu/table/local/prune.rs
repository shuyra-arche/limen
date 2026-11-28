//! Break and retire an actual empty table without withdrawing the local root.

use limen_treaty::model::InternalAddress;

use super::{
    LocalRoot, TableError, TableId,
    path::{Path, Position},
};
use crate::{
    basis::cell::CellTurn,
    metal::{
        memory::mmu::table::{
            ENTRIES, Exposure, TablePage, branch::Branch, retirement::TableProgress,
        },
        sync::treaty::TurnMode,
    },
};

#[derive(Clone, Copy)]
enum Phase {
    Breaking,
    Detached,
    Returning,
}

/// The exact original branch remains discoverable from its live parent
/// until the already prepaid source Return is fully acknowledged.
#[derive(Clone, Copy)]
pub(super) struct Pruning {
    parent: Position,
    exposure: Exposure,
    branch: Branch,
    phase: Phase,
}

fn empty(page: &TablePage, held: &mut CellTurn<'_>) -> Result<bool, TableError> {
    if page.children != 0 || page.claims.iter().any(|&bits| bits != 0) {
        return Ok(false);
    }
    for index in 0..ENTRIES {
        let word = page.cell.retained_word(held, &page.access, index)?;
        if unsafe { word.as_ptr().read_volatile() } != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

impl LocalRoot<'_, '_> {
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
    ) -> Result<Option<TableId>, TableError> {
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
            let (state, mut locked) = parent_slot.together(held, &table.state);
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
            let word = page.cell.retained_word(&mut locked, &page.access, index)?;
            let observed = u64::from_le(unsafe { word.as_ptr().read_volatile() });

            let (state, mut locked) = child_slot.together(held, &child.store.state);
            if state.first_branch().is_some() {
                return Ok(None);
            }
            let page = child.page(&mut state.node)?;
            if !table
                .format
                .matches_branch(page.cell.physical().start(), observed)
            {
                return Err(TableError::State);
            }
            if !empty(page, &mut locked)? {
                return Ok(None);
            }

            // Retain the exact detached position before the first native
            // effect. The child's hardware Cell access remains accepted.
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
            let (state, _) = parent_slot.together(held, &table.state);
            state.set_branch(slot, Some(branch));
            unsafe { word.as_ptr().write_volatile(0) };
            Ok(Some(child.id))
        })
    }

    /// Advance one original non-leaf retirement step. Whole-tree native
    /// synchronization must complete before thaw, and source refund must
    /// settle before the exact detached parent position can be reused.
    ///
    /// # Safety
    /// Keep the exclusive local context and actual table storage live.
    pub unsafe fn advance_prune(&mut self, mode: TurnMode) -> Result<TableProgress, TableError> {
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
                        let (state, mut locked) = parent_slot.together(held, &parent.store.state);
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
                        let word =
                            page.cell
                                .retained_word(&mut locked, &page.access, branch.index)?;
                        if unsafe { word.as_ptr().read_volatile() } != 0 {
                            return Err(TableError::State);
                        }
                        let (state, mut locked) = child_slot.together(held, &branch.child.state);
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
                        unsafe { page.cell.thaw(&mut locked, &page.access) }?;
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
