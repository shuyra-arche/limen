//! Walk original tree custody along an already bounded entry-index path.

use super::{Exposure, Node, TableError, TableId, TablePage, TableStore};
use crate::metal::{
    memory::mmu::treaty::{TableFormat, TableMaterial},
    sync::treaty::TurnMode,
};

pub(in crate::metal::memory::mmu) struct Position<M: TableMaterial, F: TableFormat> {
    pub(in crate::metal::memory::mmu) store: &'static TableStore<M, F>,
    pub(in crate::metal::memory::mmu) id: TableId,
    pub(in crate::metal::memory::mmu) parent: Option<(TableId, usize)>,
}

impl<M: TableMaterial, F: TableFormat> Position<M, F> {
    pub(in crate::metal::memory::mmu) fn page(
        self,
        node: &mut Node<M, F>,
    ) -> Result<&mut TablePage<M, F>, TableError<M::Error>> {
        let Node::Admitted(page) = node else {
            return Err(TableError::State);
        };
        let exposed = match self.parent {
            None => matches!(page.exposure, Exposure::Root(_)),
            Some((parent, index)) => page.exposure == Exposure::Child { parent, index },
        };
        if !page.initialized || !exposed {
            return Err(TableError::State);
        }
        Ok(page)
    }
}

pub(in crate::metal::memory::mmu) enum Path<M: TableMaterial, F: TableFormat> {
    Missing {
        parent: Position<M, F>,
        index: usize,
    },
    Leaf(Position<M, F>),
}

/// Resolve one backend-qualified path. The lowest level is at index zero.
///
/// # Safety
/// Retain the original live root and exclusive structural editing authority
/// throughout the walk. The native mappings remain accessible on this CPU.
pub(in crate::metal::memory::mmu) unsafe fn walk<M: TableMaterial, F: TableFormat>(
    root: &'static TableStore<M, F>,
    root_id: TableId,
    indices: &[usize],
    mode: TurnMode,
) -> Result<(Path<M, F>, Option<Position<M, F>>), TableError<M::Error>> {
    if root.level.checked_add(1) != Some(indices.len()) {
        return Err(TableError::Layout);
    }
    let mut previous = None;
    let mut position = Position {
        store: root,
        id: root_id,
        parent: None,
    };
    for (level, &index) in indices.iter().enumerate().rev() {
        let store = position.store;
        if store.level != level || !store.has_entry(index) {
            return Err(TableError::Layout);
        }
        if level == 0 {
            store.state.acquire(|state| {
                store.check(state, position.id)?;
                position.page(&mut state.node)?;
                Ok::<_, TableError<M::Error>>(())
            })??;
            return Ok((Path::Leaf(position), previous));
        }
        let branch = store.state.acquire(|state| {
            store.check(state, position.id)?;
            Ok::<_, TableError<M::Error>>(state.branch(index).map(|(_, branch)| branch))
        })??;
        let Some(branch) = branch else {
            return store.with_state(position.id, mode, |state, held| {
                if state.branch(index).is_some()
                    || !position.page(&mut state.node)?.vacant_live(
                        held,
                        store.format,
                        level,
                        index,
                    )?
                {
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
        if branch.detached || !store.can_parent(index, branch.child) {
            return Err(TableError::Scope);
        }
        let physical = branch.child.material(branch.id)?.1.start();
        store.with_state(position.id, mode, |state, held| {
            state.retained_branch(branch)?;
            let entry =
                position
                    .page(&mut state.node)?
                    .read_live(held, store.format, level, index)?;
            if !store.format.matches_branch(level, physical.get(), entry) {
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

impl<M: TableMaterial, F: TableFormat> Copy for Position<M, F> {}

impl<M: TableMaterial, F: TableFormat> Clone for Position<M, F> {
    fn clone(&self) -> Self {
        *self
    }
}
