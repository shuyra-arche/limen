//! Joint supply of the complete private empty-leaf forest for a bounded range.

use core::ptr::NonNull;
use limen_treaty::model::{InternalAddress, InternalRange, PhysicalAddress};

use super::super::{ENTRIES, Exposure, State, TablePage, branch::Branch};
use super::{
    LocalRoot, TableError, TableId, TableStore,
    path::{Path, Position},
    translation::LEAVES,
};
use crate::{
    basis::cell::{CellSlot, CellTurn},
    metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

// The admitted contiguous range has at most two base-page table prefixes.
const ROOTS: usize = 2;

#[derive(Clone, Copy)]
struct Publication {
    parent: Position,
    branch: Branch,
    physical: PhysicalAddress,
}

/// Every accepted root stays with its actual live parent. One retained
/// synchronization responsibility covers the whole original publication.
pub(super) struct Pending {
    publications: [Option<Publication>; ROOTS],
}

#[derive(Clone, Copy)]
struct Expected {
    branch: Branch,
    descriptor: u64,
}

type Children = [Option<Expected>; ROOTS];

fn check_children(state: &State, expected: Children) -> Result<(), TableError> {
    let count = state.branches.as_deref().map_or(0, |slots| {
        slots.iter().filter(|slot| !slot.is_empty()).count()
    });
    if count != expected.iter().flatten().count() {
        return Err(TableError::Scope);
    }
    for entry in expected.into_iter().flatten() {
        let original = state.branch(entry.branch.index).ok_or(TableError::Scope)?.1;
        if original.detached
            || original.id != entry.branch.id
            || !core::ptr::eq(original.child, entry.branch.child)
        {
            return Err(TableError::Scope);
        }
    }
    Ok(())
}

fn check_page(
    page: &TablePage,
    held: &mut CellTurn<'_>,
    expected: Children,
    private: bool,
) -> Result<(), TableError> {
    if page.children != expected.iter().flatten().count()
        || page.claims.iter().any(|&bits| bits != 0)
    {
        return Err(TableError::Occupied);
    }
    let descriptor = |index| {
        expected
            .iter()
            .flatten()
            .find(|entry| entry.branch.index == index)
            .map_or(0, |entry| entry.descriptor)
    };
    if private {
        let bytes = page.cell.bytes(held, &page.access)?;
        let (entries, []) = bytes.as_chunks_mut::<8>() else {
            unreachable!("native table geometry");
        };
        if entries.len() != ENTRIES {
            return Err(TableError::Layout);
        }
        for (index, entry) in entries.iter().enumerate() {
            if TablePage::read(entry) != descriptor(index) {
                return Err(TableError::Occupied);
            }
        }
    } else {
        for index in 0..ENTRIES {
            let word = page.cell.retained_word(held, &page.access, index)?;
            if u64::from_le(unsafe { word.as_ptr().read_volatile() }) != descriptor(index) {
                return Err(TableError::Occupied);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Anchor {
    parent: Position,
    index: usize,
    first: InternalAddress,
    last: InternalAddress,
}

impl Anchor {
    fn same(self, parent: Position, index: usize) -> bool {
        self.parent.id == parent.id && self.index == index
    }
}

/// Visit both ends of the required subtree, checking the exact set of
/// children of every visited table. A contiguous range of at most LEAVES
/// pages covers at most two leaf tables; the two walks cover the entire
/// required private tree, even when they share a prefix. The caller keeps
/// the private preparation exclusive through final acceptance.
fn inspect_private(
    root: &'static TableStore,
    id: TableId,
    anchor: Anchor,
    mode: TurnMode,
) -> Result<Children, TableError> {
    let mut head = [None; ROOTS];
    for address in [anchor.first, anchor.last] {
        let mut position = Position {
            store: root,
            id,
            parent: None,
        };
        for _ in 0..=root.level {
            let store = position.store;
            let level = store.level;
            let index = store
                .format
                .index(address, level)
                .ok_or(TableError::Layout)?;
            let shift = 12 + 9 * (level + 1);
            let other = if address == anchor.first {
                anchor.last
            } else {
                anchor.first
            };
            let second = if level != 0 && address.get() >> shift == other.get() >> shift {
                store
                    .format
                    .index(other, level)
                    .filter(|&other| other != index)
            } else {
                None
            };
            let branches = store.state.acquire(|state| {
                store.check(state, position.id)?;
                let mut branches = [None; ROOTS];
                if level != 0 {
                    for (slot, index) in [Some(index), second].into_iter().enumerate() {
                        let Some(index) = index else { continue };
                        let branch = state.branch(index).ok_or(TableError::Layout)?.1;
                        if branch.detached
                            || branch.child.level + 1 != level
                            || branch.child.format != store.format
                        {
                            return Err(TableError::Scope);
                        }
                        branches[slot] = Some(branch);
                    }
                }
                Ok(branches)
            })??;
            let mut expected = [None; ROOTS];
            for (slot, branch) in branches.into_iter().enumerate() {
                if let Some(branch) = branch {
                    let physical = branch.child.cell(branch.id)?.1.start();
                    expected[slot] = Some(Expected {
                        branch,
                        descriptor: store.format.branch(physical).ok_or(TableError::Layout)?,
                    });
                }
            }
            store.with_node(position.id, mode, |node, held| {
                let private = position.parent.is_none();
                let page = if private {
                    node.private()?
                } else {
                    position.page(node)?
                };
                check_page(page, held, expected, private)
            })?;
            store.state.acquire(|state| {
                store.check(state, position.id)?;
                check_children(state, expected)
            })??;
            if position.parent.is_none() {
                head = expected;
            }
            let Some(branch) = branches[0] else {
                break;
            };
            position = Position {
                store: branch.child,
                id: branch.id,
                parent: Some((position.id, index)),
            };
        }
    }
    Ok(head)
}

#[derive(Clone, Copy)]
struct Candidate {
    anchor: Anchor,
    branch: Branch,
    expected: Children,
    parent_cell: &'static CellSlot,
    child_cell: &'static CellSlot,
}

#[derive(Clone, Copy)]
struct Commit {
    publication: Publication,
    slot: usize,
    children: usize,
    word: NonNull<u64>,
    descriptor: u64,
}

impl Candidate {
    fn preflight(
        self,
        held: &mut TurnAccess<'_>,
        prior: Option<Commit>,
    ) -> Result<Commit, TableError> {
        let parent = self.anchor.parent;
        let index = self.anchor.index;
        let (state, mut locked) = self.parent_cell.together(held, &parent.store.state);
        parent.store.check(state, parent.id)?;
        if state.branch(index).is_some() {
            return Err(TableError::Occupied);
        }
        let prior = prior.filter(|prior| prior.publication.parent.id == parent.id);
        let slot = state
            .branches
            .as_deref()
            .and_then(|slots| {
                slots.iter().enumerate().find_map(|(slot, entry)| {
                    (entry.is_empty() && prior.is_none_or(|prior| prior.slot != slot))
                        .then_some(slot)
                })
            })
            .ok_or(TableError::Exhausted)?;
        let page = parent.page(&mut state.node)?;
        let children = page
            .children
            .checked_add(1 + usize::from(prior.is_some()))
            .ok_or(TableError::Exhausted)?;
        let word = page.cell.retained_word(&mut locked, &page.access, index)?;
        if unsafe { word.as_ptr().read_volatile() } != 0 {
            return Err(TableError::Occupied);
        }

        let child = self.branch.child;
        let (state, mut locked) = self.child_cell.together(held, &child.state);
        child.check(state, self.branch.id)?;
        check_children(state, self.expected)?;
        let page = state.node.private()?;
        // A complete private-byte check also establishes the original
        // accepted exclusive Cell access required by freeze. Nothing can
        // change it before the commit while this plan remains held.
        check_page(page, &mut locked, self.expected, true)?;
        let physical = page.cell.physical().start();
        let descriptor = parent
            .store
            .format
            .branch(physical)
            .ok_or(TableError::Layout)?;
        Ok(Commit {
            publication: Publication {
                parent,
                branch: self.branch,
                physical,
            },
            slot,
            children,
            word,
            descriptor,
        })
    }

    fn commit(self, held: &mut TurnAccess<'_>, change: Commit) {
        let parent = change.publication.parent;
        let child = self.branch.child;
        let (state, mut locked) = self.child_cell.together(held, &child.state);
        let page = state.node.private().expect("preflighted private page");
        page.cell
            .freeze(&mut locked, &page.access)
            .expect("preflighted exclusive access");
        page.exposure = Exposure::Child {
            parent: parent.id,
            index: self.branch.index,
        };

        let (state, _) = self.parent_cell.together(held, &parent.store.state);
        let page = parent
            .page(&mut state.node)
            .expect("preflighted retained parent");
        page.children = change.children;
        state.set_branch(change.slot, Some(self.branch));
    }
}

impl LocalRoot<'_, '_> {
    pub(crate) fn has_pending_supply(&self) -> bool {
        self.supply.is_some()
    }

    /// Inspect the next missing table level in the actual owned path.
    /// None means a complete base-page path, not necessarily a vacant leaf.
    pub fn missing_table(
        &self,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<Option<usize>, TableError> {
        match self.path(address, mode)? {
            Path::Missing { parent, .. } => Ok(Some(parent.store.level - 1)),
            Path::Leaf(_) => Ok(None),
        }
    }

    /// Accept all missing private subtrees for one complete bounded range.
    /// Roots are supplied in ascending address order of the actual missing
    /// live entries. Existing leaf paths do not consume a supplied root.
    /// Err leaves every supplied subtree private. Ok transfers the entire
    /// forest and records its native synchronization before any live Make.
    ///
    /// # Safety
    /// The caller exclusively owns all supplied private subtrees. Exclude
    /// independent editing, retirement and publication throughout validation
    /// and acceptance. Retain coherent working mappings for their complete
    /// lifetime. The original local context owns every native walk, and the
    /// new paths are not required for execution continuity.
    pub unsafe fn supply_paths(
        &mut self,
        range: InternalRange,
        roots: &[(&'static TableStore, TableId)],
        mode: TurnMode,
    ) -> Result<(), TableError> {
        let length = range.length().get();
        if !range.start().get().is_multiple_of(4096) || !length.is_multiple_of(4096) {
            return Err(TableError::Layout);
        }
        let pages = length / 4096;
        if pages > LEAVES as u64 || roots.len() > ROOTS {
            return Err(TableError::Exhausted);
        }
        let mut anchors: [Option<Anchor>; ROOTS] = [None; ROOTS];
        let mut count = 0;
        for page in 0..pages {
            let address = InternalAddress::new(range.start().get() + page * 4096);
            match self.path(address, mode)? {
                Path::Leaf(position) => {
                    let index = position
                        .store
                        .format
                        .index(address, 0)
                        .ok_or(TableError::Layout)?;
                    position.store.with_node(position.id, mode, |node, held| {
                        let page = position.page(node)?;
                        let word = page.cell.retained_word(held, &page.access, index)?;
                        if super::translation::claim(page, index)
                            || unsafe { word.as_ptr().read_volatile() } != 0
                        {
                            return Err(TableError::Occupied);
                        }
                        Ok(())
                    })?;
                }
                Path::Missing { parent, index } => {
                    if let Some(anchor) = anchors
                        .iter_mut()
                        .flatten()
                        .find(|anchor| anchor.same(parent, index))
                    {
                        anchor.last = address;
                    } else {
                        let slot = anchors.get_mut(count).ok_or(TableError::Exhausted)?;
                        *slot = Some(Anchor {
                            parent,
                            index,
                            first: address,
                            last: address,
                        });
                        count += 1;
                    }
                }
            }
        }
        if count == 0 {
            return Err(TableError::Occupied);
        }
        if roots.len() != count {
            return Err(TableError::Layout);
        }
        if roots.len() == 2 && (roots[0].1 == roots[1].1 || core::ptr::eq(roots[0].0, roots[1].0)) {
            return Err(TableError::Scope);
        }
        let mut candidates = [None; ROOTS];
        for (slot, (anchor, &(child, id))) in anchors.into_iter().flatten().zip(roots).enumerate() {
            let parent = anchor.parent;
            if parent.store.level != child.level + 1 || parent.store.format != child.format {
                return Err(TableError::Layout);
            }
            candidates[slot] = Some(Candidate {
                anchor,
                branch: Branch {
                    index: anchor.index,
                    child,
                    id,
                    detached: false,
                },
                expected: inspect_private(child, id, anchor, mode)?,
                parent_cell: parent.store.cell_slot(parent.id)?,
                child_cell: child.cell_slot(id)?,
            });
        }

        // Each independent root contributes two actual TableStore/Cell
        // pairs. The shared-parent case deduplicates to six Turns.
        let mut workspace = TurnWorkspace::<8>::new();
        let mut plan = workspace.plan();
        for candidate in candidates.iter().flatten() {
            plan.insert(&candidate.anchor.parent.store.state)
                .expect("bounded parent");
            candidate.parent_cell.plan(&mut plan);
            plan.insert(&candidate.branch.child.state)
                .expect("bounded child");
            candidate.child_cell.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let mut changes = [None; ROOTS];
            for (index, candidate) in candidates.iter().flatten().enumerate() {
                changes[index] = Some(candidate.preflight(held, changes[0])?);
            }
            // Complete validation precedes any write. Preserve exact custody
            // for every subtree before making even the first root reachable.
            for (candidate, change) in candidates.iter().flatten().zip(changes.iter().flatten()) {
                candidate.commit(held, *change);
            }
            self.supply = Some(Pending {
                publications: changes.map(|change| change.map(|change| change.publication)),
            });
            unsafe { self.control.order_table() };
            for change in changes.iter().flatten() {
                unsafe {
                    change
                        .word
                        .as_ptr()
                        .write_volatile(change.descriptor.to_le())
                };
            }
            Ok(())
        })?
    }

    /// Complete the original accepted forest, outside the table Turns.
    /// Any failed readback preserves the whole original pending effect.
    ///
    /// # Safety
    /// The original local context and retained table material remain live
    /// under the same platform qualifications.
    pub unsafe fn advance_supply(&mut self, mode: TurnMode) -> Result<(), TableError> {
        let Some(pending) = self.supply.as_ref() else {
            return Ok(());
        };
        if self.installed().is_none() {
            return Err(TableError::State);
        }
        unsafe { self.control.synchronize_tree(self.next) }.map_err(TableError::Switch)?;
        for publication in pending.publications.iter().flatten() {
            let Publication {
                parent,
                branch,
                physical,
            } = *publication;
            parent.store.with_branch(
                parent.id,
                branch,
                mode,
                |held, parent_slot, child_slot| {
                    let (state, mut locked) = parent_slot.together(held, &parent.store.state);
                    let retained = state.branch(branch.index).ok_or(TableError::State)?.1;
                    if retained.id != branch.id
                        || !core::ptr::eq(retained.child, branch.child)
                        || retained.detached
                    {
                        return Err(TableError::Scope);
                    }
                    let page = parent.page(&mut state.node)?;
                    let word = page
                        .cell
                        .retained_word(&mut locked, &page.access, branch.index)?;
                    let observed = u64::from_le(unsafe { word.as_ptr().read_volatile() });
                    if !parent.store.format.matches_branch(physical, observed) {
                        return Err(TableError::State);
                    }

                    let (state, _) = child_slot.together(held, &branch.child.state);
                    let child = Position {
                        store: branch.child,
                        id: branch.id,
                        parent: Some((parent.id, branch.index)),
                    };
                    if child.page(&mut state.node)?.cell.physical().start() != physical {
                        return Err(TableError::Scope);
                    }
                    Ok(())
                },
            )?;
        }
        self.supply = None;
        Ok(())
    }
}
