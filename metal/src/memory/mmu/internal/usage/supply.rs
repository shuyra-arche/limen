//! Joint supply of the complete private empty-leaf forest for a bounded range.

use crate::model::{InternalAddress, InternalRange, PhysicalAddress};

use super::{
    Exposure, LocalTableError, TableError, TableId, TableStore, Usage,
    edit::LEAVES,
    path::{Path, Position},
};
use crate::memory::mmu::{
    internal::{
        InternalFormat,
        descriptor::{self, PAGE_BYTES},
        table::live_entry,
    },
    table::{branch::Branch as CommonBranch, subtree},
    treaty::TableMaterial,
};

// The admitted contiguous range has at most two base-page table prefixes.
const ROOTS: usize = 2;
type Branch<M> = CommonBranch<M, InternalFormat>;

struct Publication<M: TableMaterial> {
    parent: Position<M>,
    branch: Branch<M>,
    physical: PhysicalAddress,
}

/// Every accepted root stays with its actual live parent. One retained
/// synchronization responsibility covers the whole original publication.
pub(super) struct Pending<M: TableMaterial> {
    publications: [Option<Publication<M>>; ROOTS],
}

type Children<M> = subtree::Children<M, InternalFormat, ROOTS>;

struct Anchor<M: TableMaterial> {
    parent: Position<M>,
    index: usize,
    first: InternalAddress,
    last: InternalAddress,
}

impl<M: TableMaterial> Anchor<M> {
    fn same(self, parent: Position<M>, index: usize) -> bool {
        self.parent.id == parent.id && self.index == index
    }
}

struct Candidate<M: TableMaterial> {
    anchor: Anchor<M>,
    branch: Branch<M>,
    expected: Children<M>,
    parent_cell: &'static M::Slot,
    child_cell: &'static M::Slot,
}

struct Commit<M: TableMaterial> {
    publication: Publication<M>,
    slot: usize,
    children: usize,
    word: descriptor::LiveEntry,
    descriptor: u64,
}

impl<M: TableMaterial> Candidate<M> {
    fn preflight(
        self,
        held: &mut M::Access<'_>,
        prior: Option<Commit<M>>,
    ) -> Result<Commit<M>, TableError<M::Error>> {
        let parent = self.anchor.parent;
        let index = self.anchor.index;
        let (state, mut locked) = M::together(self.parent_cell, held, &parent.store.state);
        parent.store.check(state, parent.id)?;
        let prior = prior.filter(|prior| prior.publication.parent.id == parent.id);
        if prior.is_some_and(|prior| prior.publication.branch.index == index) {
            return Err(TableError::Occupied);
        }
        let slot = state.reserve_branch(index, prior.map(|entry| entry.slot))?;
        let page = parent.page(&mut state.node)?;
        let children = page
            .children
            .checked_add(1 + usize::from(prior.is_some()))
            .ok_or(TableError::Exhausted)?;
        if !page.vacant_live(&mut locked, parent.store.format, parent.store.level, index)? {
            return Err(TableError::Occupied);
        }
        let word = live_entry(page, &mut locked, index)?;
        drop(locked);

        let child = self.branch.child;
        let (state, mut locked) = M::together(self.child_cell, held, &child.state);
        let position = Position {
            store: child,
            id: self.branch.id,
            parent: None,
        };
        // Inspect the original accepted private bytes before the freeze.
        child.check_subtree_page(state, &mut locked, position, &self.expected)?;
        let page = state.node.private()?;
        let physical = page.physical().start();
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

    fn commit(self, held: &mut M::Access<'_>, change: Commit<M>) {
        let parent = change.publication.parent;
        let child = self.branch.child;
        let (state, mut locked) = M::together(self.child_cell, held, &child.state);
        let page = state.node.private().expect("preflighted private page");
        page.material
            .freeze(&mut locked)
            .expect("preflighted exclusive access");
        page.exposure = Exposure::Child {
            parent: parent.id,
            index: self.branch.index,
        };
        drop(locked);

        let (state, _) = M::together(self.parent_cell, held, &parent.store.state);
        let page = parent
            .page(&mut state.node)
            .expect("preflighted retained parent");
        page.children = change.children;
        state.set_branch(change.slot, Some(self.branch));
    }
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    pub fn has_pending_supply(&self) -> bool {
        self.supply.is_some()
    }

    /// Inspect the next missing table level in the actual owned path.
    /// None means a complete base-page path, not necessarily a vacant leaf.
    pub fn missing_table(
        &self,
        address: InternalAddress,
        mode: M::Mode,
    ) -> Result<Option<usize>, TableError<M::Error>> {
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
        roots: &[(&'static TableStore<M>, TableId)],
        mode: M::Mode,
    ) -> Result<(), TableError<M::Error>> {
        if self.has_live_peer() {
            return Err(TableError::State);
        }
        if self.private_conflict(range).is_some() {
            return Err(TableError::Scope);
        }
        let length = range.length().get();
        if !range.start().get().is_multiple_of(PAGE_BYTES) || !length.is_multiple_of(PAGE_BYTES) {
            return Err(TableError::Layout);
        }
        let pages = length / PAGE_BYTES;
        if pages > LEAVES as u64 || roots.len() > ROOTS {
            return Err(TableError::Exhausted);
        }
        let mut anchors: [Option<Anchor<M>>; ROOTS] = [None; ROOTS];
        let mut count = 0;
        for page in 0..pages {
            let address = InternalAddress::new(range.start().get() + page * PAGE_BYTES);
            match self.path(address, mode)? {
                Path::Leaf(position) => {
                    let index = position
                        .store
                        .format
                        .index(address, 0)
                        .ok_or(TableError::Layout)?;
                    position.store.with_node(position.id, mode, |node, held| {
                        let page = position.page(node)?;
                        if !page.vacant_live(held, position.store.format, 0, index)? {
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
            if !parent.store.can_parent(anchor.index, child) {
                return Err(TableError::Layout);
            }
            let top = child.level;
            let first = child
                .format
                .indices(anchor.first, top)
                .ok_or(TableError::Layout)?;
            let last = child
                .format
                .indices(anchor.last, top)
                .ok_or(TableError::Layout)?;
            candidates[slot] = Some(Candidate {
                anchor,
                branch: Branch {
                    index: anchor.index,
                    child,
                    id,
                    detached: false,
                },
                expected: child.inspect_subtree(id, [&first[..=top], &last[..=top]], mode)?,
                parent_cell: parent.store.material_slot(parent.id)?,
                child_cell: child.material_slot(id)?,
            });
        }

        // Each independent root contributes two actual table and material
        // pairs. The shared-parent case deduplicates to six Turns.
        let mut workspace = M::workspace::<8>();
        let mut plan = M::start_plan(&mut workspace);
        for candidate in candidates.iter().flatten() {
            M::include(&mut plan, &candidate.anchor.parent.store.state).expect("bounded parent");
            M::plan(candidate.parent_cell, &mut plan);
            M::include(&mut plan, &candidate.branch.child.state).expect("bounded child");
            M::plan(candidate.child_cell, &mut plan);
        }
        let local = self.scope.local_mut().map_err(|_| TableError::State)?;
        M::acquire(plan, mode, |held| {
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
            unsafe { local.control.order_table() };
            for change in changes.iter().flatten() {
                unsafe { change.word.write(change.descriptor) };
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
    pub unsafe fn advance_supply(
        &mut self,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        let Some(pending) = self.supply.as_ref() else {
            return Ok(());
        };
        if self.installed().is_none() {
            return Err(TableError::State.into());
        }
        let local = self.scope.local_mut()?;
        unsafe { local.control.synchronize_tree(local.next) }?;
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
                    let (state, mut locked) = M::together(parent_slot, held, &parent.store.state);
                    state.retained_branch(branch)?;
                    let page = parent.page(&mut state.node)?;
                    let word = live_entry(page, &mut locked, branch.index)?;
                    let observed = unsafe { word.read() };
                    if !parent.store.format.matches_branch(physical, observed) {
                        return Err(TableError::State);
                    }
                    drop(locked);

                    let (state, _) = M::together(child_slot, held, &branch.child.state);
                    let child = Position {
                        store: branch.child,
                        id: branch.id,
                        parent: Some((parent.id, branch.index)),
                    };
                    if child.page(&mut state.node)?.physical().start() != physical {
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

impl<M: TableMaterial> Copy for Publication<M> {}
impl<M: TableMaterial> Clone for Publication<M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: TableMaterial> Copy for Anchor<M> {}
impl<M: TableMaterial> Clone for Anchor<M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: TableMaterial> Copy for Candidate<M> {}
impl<M: TableMaterial> Clone for Candidate<M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: TableMaterial> Copy for Commit<M> {}
impl<M: TableMaterial> Clone for Commit<M> {
    fn clone(&self) -> Self {
        *self
    }
}
