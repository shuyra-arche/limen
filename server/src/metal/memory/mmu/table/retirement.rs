//! Bounded retirement of the original unreachable owned tree.
//! Detached branches keep their exact child until its return is acknowledged.
//! The exclusive root owner advances the original outstanding refund.

use super::{Exposure, Node, State, TableError, TableId, TablePage, TableStore, branch::Branch};
use crate::metal::{
    memory::allocator::treaty::{AllocationId, Retired, ReturnReceipt},
    sync::treaty::{TurnMode, TurnWorkspace},
};
use limen_treaty::model::PhysicalRange;

use crate::metal::memory::mmu::treaty::{TableFormat, TableMaterial};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableProgress {
    Pending,
    Complete,
}

struct Position<M: TableMaterial, F: TableFormat> {
    store: &'static TableStore<M, F>,
    id: TableId,
}

struct Parent<M: TableMaterial, F: TableFormat> {
    position: Position<M, F>,
    branch: Branch<M, F>,
    exposure: Exposure<F::RootBorrow>,
}

#[derive(Clone, Copy)]
enum Phase {
    Material,
    Returning,
    Refunded,
    Acknowledged,
}

struct Pending<M: TableMaterial, F: TableFormat> {
    position: Position<M, F>,
    parent: Option<Parent<M, F>>,
    allocation: AllocationId,
    physical: PhysicalRange,
    material: Option<Retired>,
    receipt: Option<ReturnReceipt>,
    phase: Phase,
}

pub(in crate::metal::memory::mmu) struct Traversal<M: TableMaterial, F: TableFormat> {
    root: Position<M, F>,
    pending: Option<Pending<M, F>>,
}

impl<M: TableMaterial, F: TableFormat> Traversal<M, F> {
    pub(in crate::metal::memory::mmu) const fn new(
        store: &'static TableStore<M, F>,
        id: TableId,
    ) -> Self {
        Self {
            root: Position { store, id },
            pending: None,
        }
    }

    /// Transfer a page already proven unreachable by the original live
    /// non-leaf retirement. Reuse the same prepaid return position that
    /// whole-tree retirement uses; never maintain two return pipelines.
    pub(in crate::metal::memory::mmu) fn begin_pruned(
        &mut self,
        parent: &'static TableStore<M, F>,
        parent_id: TableId,
        exposure: Exposure<F::RootBorrow>,
        branch: Branch<M, F>,
        mode: TurnMode,
    ) -> Result<(), TableError<M::Error>> {
        let position = Position {
            store: branch.child,
            id: branch.id,
        };
        position.return_page(
            self.root.id,
            Some(Parent {
                position: Position {
                    store: parent,
                    id: parent_id,
                },
                branch,
                exposure,
            }),
            &mut self.pending,
            mode,
        )
    }

    /// Advance exactly one previously received page return. The original
    /// branch position remains occupied through physical refund and receipt
    /// acknowledgement, regardless of whether its parent is still live.
    pub(in crate::metal::memory::mmu) fn advance_return(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        let root = self.root.id;
        let pending = self.pending.as_mut().ok_or(TableError::State)?;
        match pending.phase {
            Phase::Material => {
                let material = pending.material.take().expect("original retired material");
                if let Err((material, error)) =
                    unsafe { material.begin_return(&mut pending.receipt) }
                {
                    pending.material = Some(material);
                    return Err(TableError::Return(error));
                }
                pending.phase = Phase::Returning;
            }
            Phase::Returning => {
                let returned = pending
                    .receipt
                    .as_ref()
                    .expect("original receipt")
                    .finish(mode)
                    .map_err(TableError::Return)?;
                if returned.allocation != pending.allocation
                    || returned.physical != pending.physical
                {
                    return Err(TableError::Scope);
                }
                pending.phase = Phase::Refunded;
            }
            Phase::Refunded => {
                pending
                    .receipt
                    .as_ref()
                    .expect("completed receipt")
                    .acknowledge()
                    .map_err(TableError::Return)?;
                pending.receipt = None;
                pending.phase = Phase::Acknowledged;
            }
            Phase::Acknowledged => {
                pending.release(root, mode)?;
                self.pending = None;
                return Ok(TableProgress::Complete);
            }
        }

        Ok(TableProgress::Pending)
    }

    /// One bounded step, with no Turn held across an Allocator call.
    /// The original owner has already closed the root to editing and new
    /// users, and confirmed withdrawal of its native accesses and walks.
    pub(in crate::metal::memory::mmu) fn advance(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, TableError<M::Error>> {
        let root = self.root.id;
        if let Some(pending) = self.pending.as_ref() {
            let root_return = pending.position.id == root;
            let progress = self.advance_return(mode)?;
            if root_return && progress == TableProgress::Complete {
                return Ok(TableProgress::Complete);
            }
            return Ok(TableProgress::Pending);
        }

        // Follow the actual retained branch records, not a second directory.
        // Every descent reduces the admitted level. A detached child is
        // still discoverable from the root until its original return settles.
        let mut position = self.root;
        let mut parent = None;
        for _ in 0..=self.root.store.level {
            let branch = position.first(root)?;
            let Some(branch) = branch else {
                position.return_page(root, parent, &mut self.pending, mode)?;
                return Ok(TableProgress::Pending);
            };
            if !branch.detached {
                position.detach(root, branch, mode)?;
                return Ok(TableProgress::Pending);
            }
            if !position.store.can_parent(branch.index, branch.child) {
                return Err(TableError::State);
            }
            parent = Some(Parent {
                position,
                branch,
                exposure: Exposure::Retiring(root),
            });
            position = Position {
                store: branch.child,
                id: branch.id,
            };
        }
        Err(TableError::State)
    }
}

fn retiring<M: TableMaterial, F: TableFormat>(
    node: &mut Node<M, F>,
    root: TableId,
) -> Result<&mut TablePage<M, F>, TableError<M::Error>> {
    match node {
        Node::Admitted(page) if page.exposure == Exposure::Retiring(root) => Ok(page),
        _ => Err(TableError::State),
    }
}

impl<M: TableMaterial, F: TableFormat> Position<M, F> {
    fn first(self, root: TableId) -> Result<Option<Branch<M, F>>, TableError<M::Error>> {
        self.store.state.acquire(|state| {
            self.store.check(state, self.id)?;
            let children = retiring(&mut state.node, root)?.children;
            let first = state.first_branch();
            if (children == 0) != first.is_none() {
                return Err(TableError::State);
            }
            Ok(first)
        })?
    }

    fn detach(
        self,
        root: TableId,
        branch: Branch<M, F>,
        mode: TurnMode,
    ) -> Result<(), TableError<M::Error>> {
        let child = branch.child;
        if !self.store.can_parent(branch.index, child) {
            return Err(TableError::Layout);
        }
        self.store
            .with_branch(self.id, branch, mode, |held, parent_slot, child_slot| {
                let (parent, mut cell) = M::together(parent_slot, held, &self.store.state);
                let index = parent.retained_branch(branch)?;
                if branch.detached {
                    return Err(TableError::State);
                }
                let page = retiring(&mut parent.node, root)?;
                let format = self.store.format;
                let level = self.store.level;
                let encoded =
                    unsafe { F::read_private(page.entry(&mut cell, format, level, branch.index)?) };
                drop(cell);

                let (child_state, mut cell) = M::together(child_slot, held, &child.state);
                let Node::Admitted(page) = &mut child_state.node else {
                    return Err(TableError::State);
                };
                if page.exposure
                    != (Exposure::Child {
                        parent: self.id,
                        index: branch.index,
                    })
                    || !self
                        .store
                        .format
                        .matches_branch(level, page.physical().start(), encoded)
                {
                    return Err(TableError::State);
                }
                // This parent is already unreachable by native hardware and
                // cannot be republished. Thaw the exact child into retirement,
                // never into ordinary private access.
                unsafe { page.material.thaw(&mut cell) }.map_err(TableError::Material)?;
                page.exposure = Exposure::Retiring(root);
                drop(cell);

                let (parent, mut cell) = M::together(parent_slot, held, &self.store.state);
                let page = retiring(&mut parent.node, root).expect("original retiring parent");
                self.store.format.publish_private(
                    page.entry(&mut cell, format, level, branch.index)
                        .expect("original entry"),
                    format.empty(level),
                );
                // Keep both the child locator and its counted obligation.
                parent.set_branch(
                    index,
                    Some(Branch {
                        detached: true,
                        ..branch
                    }),
                );
                Ok(())
            })
    }

    fn return_page(
        self,
        root: TableId,
        parent: Option<Parent<M, F>>,
        pending: &mut Option<Pending<M, F>>,
        mode: TurnMode,
    ) -> Result<(), TableError<M::Error>> {
        if pending.is_some() {
            return Err(TableError::Occupied);
        }
        self.store.with_node(self.id, mode, |node, held| {
            let page = retiring(node, root)?;
            if page.children != 0 {
                return Err(TableError::State);
            }
            let allocation = page.material.info().allocation;
            let physical = page.physical();
            let material =
                unsafe { page.material.retire(held, self.id) }.map_err(TableError::Material)?;
            *node = Node::Returning { root, allocation };
            // Publish the exact material into its prepaid receiver while
            // the original table state is still protected.
            *pending = Some(Pending {
                position: self,
                parent,
                allocation,
                physical,
                material: Some(material),
                receipt: None,
                phase: Phase::Material,
            });
            Ok(())
        })
    }
}

impl<M: TableMaterial, F: TableFormat> Pending<M, F> {
    fn check(&self, root: TableId, state: &State<M, F>) -> Result<(), TableError<M::Error>> {
        self.position.store.check(state, self.position.id)?;
        if !matches!(state.node, Node::Returning { root: owner, allocation }
            if owner == root && allocation == self.allocation)
            || state.first_branch().is_some()
        {
            return Err(TableError::State);
        }
        Ok(())
    }

    /// Release the original node only after the source acknowledged the
    /// exact receipt. A failed acquisition leaves this Acknowledged phase
    /// intact, so retry cannot repeat the refund or its acknowledgement.
    fn release(&self, root: TableId, mode: TurnMode) -> Result<(), TableError<M::Error>> {
        let store = self.position.store;
        let Some(Parent {
            position: parent,
            branch,
            exposure,
        }) = self.parent
        else {
            if self.position.id != root {
                return Err(TableError::Scope);
            }
            return store.state.acquire(|state| {
                self.check(root, state)?;
                state.node = Node::Vacant;
                Ok(())
            })?;
        };
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&parent.store.state).expect("parent retirement");
        plan.insert(&store.state).expect("original return node");
        plan.acquire(mode, |held| {
            let (parent_state, child_state) = held
                .access_pair(&parent.store.state, &store.state)
                .expect("original parent and child");
            self.check(root, child_state)?;
            parent.store.check(parent_state, parent.id)?;
            let (index, retained) = parent_state.branch(branch.index).ok_or(TableError::State)?;
            if retained.id != self.position.id
                || !retained.detached
                || !core::ptr::eq(retained.child, store)
            {
                return Err(TableError::Scope);
            }
            let Node::Admitted(page) = &mut parent_state.node else {
                return Err(TableError::State);
            };
            if page.exposure != exposure {
                return Err(TableError::State);
            }
            page.children = page.children.checked_sub(1).ok_or(TableError::State)?;
            parent_state.set_branch(index, None);
            child_state.node = Node::Vacant;
            Ok(())
        })?
    }
}

impl<M: TableMaterial, F: TableFormat> Copy for Position<M, F> {}
impl<M: TableMaterial, F: TableFormat> Clone for Position<M, F> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: TableMaterial, F: TableFormat> Copy for Parent<M, F> {}
impl<M: TableMaterial, F: TableFormat> Clone for Parent<M, F> {
    fn clone(&self) -> Self {
        *self
    }
}

/// One durable cursor into the original tree. A completed return remains
/// settled even after callers reuse the original node storage.
#[must_use]
pub struct Retirement<M: TableMaterial, F: TableFormat>(Option<Traversal<M, F>>);

impl<M: TableMaterial, F: TableFormat> Retirement<M, F> {
    #[cfg(limen_cooperative)]
    pub(crate) fn root_id(&self) -> Option<TableId> {
        self.0.as_ref().map(|traversal| traversal.root.id)
    }

    pub(in crate::metal::memory::mmu) fn new(
        table: &'static TableStore<M, F>,
        id: TableId,
    ) -> Self {
        Self(Some(Traversal::new(table, id)))
    }

    pub fn advance(&mut self, mode: TurnMode) -> Result<TableProgress, TableError<M::Error>> {
        let Some(current) = self.0.as_mut() else {
            return Ok(TableProgress::Complete);
        };
        let progress = current.advance(mode)?;
        if progress == TableProgress::Complete {
            self.0 = None;
        }
        Ok(progress)
    }
}
