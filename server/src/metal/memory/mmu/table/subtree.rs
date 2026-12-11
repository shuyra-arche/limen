//! Preflight a supplied private subtree against its complete bounded paths.

use limen_treaty::model::PhysicalAddress;

use super::{State, TableError, TableId, TableStore, branch::Branch, path::Position};
use crate::metal::{
    memory::mmu::treaty::{TableFormat, TableMaterial},
    sync::treaty::TurnMode,
};

pub(in crate::metal::memory::mmu) type Children<M, F, const N: usize> =
    [Option<(Branch<M, F>, PhysicalAddress)>; N];

impl<M: TableMaterial, F: TableFormat> TableStore<M, F> {
    pub(in crate::metal::memory::mmu) fn check_subtree_page<const N: usize>(
        &self,
        state: &mut State<M, F>,
        held: &mut M::Turn<'_>,
        position: Position<M, F>,
        expected: &Children<M, F, N>,
    ) -> Result<(), TableError<M::Error>> {
        self.check(state, position.id)?;
        let branches = state.branches.as_deref().map_or(0, |slots| {
            slots.iter().filter(|slot| !slot.is_empty()).count()
        });
        if branches != expected.iter().flatten().count() {
            return Err(TableError::Scope);
        }
        for (branch, _) in expected.iter().flatten() {
            state.retained_branch(*branch)?;
        }
        let private = position.parent.is_none();
        let page = if private {
            state.node.private()?
        } else {
            position.page(&mut state.node)?
        };
        if page.children != branches {
            return Err(TableError::State);
        }
        let entries = self
            .format
            .layout(self.level)
            .ok_or(TableError::Layout)?
            .entries;
        for index in 0..entries {
            if self.format.claimed(&page.claims, index) {
                return Err(TableError::Occupied);
            }
            let entry = if private {
                unsafe { F::read_private(page.entry(held, self.format, self.level, index)?) }
            } else {
                page.read_live(held, self.format, self.level, index)?
            };
            let address = expected
                .iter()
                .flatten()
                .find_map(|(branch, address)| (branch.index == index).then_some(*address));
            let matches = match address {
                Some(address) => self.format.matches_branch(self.level, address.get(), entry),
                None => entry == self.format.empty(self.level),
            };
            if !matches {
                return Err(TableError::Occupied);
            }
        }
        Ok(())
    }

    /// Check every supplied path and reject extra or missing child custody.
    /// The caller retains exclusive access to the whole private preparation
    /// until its final Turn, where it rechecks the returned root expectations.
    pub(in crate::metal::memory::mmu) fn inspect_subtree<const N: usize>(
        &'static self,
        id: TableId,
        paths: [&[usize]; N],
        mode: TurnMode,
    ) -> Result<Children<M, F, N>, TableError<M::Error>> {
        if paths.is_empty()
            || paths
                .iter()
                .any(|path| self.level.checked_add(1) != Some(path.len()))
        {
            return Err(TableError::Layout);
        }
        let mut root = [None; N];
        for path in paths {
            let mut position = Position {
                store: self,
                id,
                parent: None,
            };
            for (level, &index) in path.iter().enumerate().rev() {
                let store = position.store;
                if store.level != level || !store.has_entry(index) {
                    return Err(TableError::Layout);
                }
                let expected = store.state.acquire(|state| {
                    store.check(state, position.id)?;
                    let mut expected = [None; N];
                    let mut count = 0;
                    if level != 0 {
                        for candidate in paths {
                            let entry = candidate[level];
                            if candidate[level + 1..] != path[level + 1..]
                                || expected[..count].contains(&Some(entry))
                            {
                                continue;
                            }
                            expected[count] = Some(entry);
                            count += 1;
                        }
                    }
                    let mut branches = [None; N];
                    for (slot, entry) in expected.into_iter().flatten().enumerate() {
                        let branch = state.branch(entry).ok_or(TableError::Layout)?.1;
                        if branch.detached || !store.can_parent(entry, branch.child) {
                            return Err(TableError::Scope);
                        }
                        branches[slot] = Some(branch);
                    }
                    Ok(branches)
                })??;
                let mut children = [None; N];
                for (slot, branch) in expected.into_iter().flatten().enumerate() {
                    let address = branch.child.material(branch.id)?.1.start();
                    children[slot] = Some((branch, address));
                }
                store.with_state(position.id, mode, |state, material| {
                    store.check_subtree_page(state, material, position, &children)
                })?;
                if position.parent.is_none() {
                    root = children;
                }
                if level == 0 {
                    break;
                }
                let (branch, _) = children
                    .into_iter()
                    .flatten()
                    .find(|(branch, _)| branch.index == index)
                    .ok_or(TableError::State)?;
                position = Position {
                    store: branch.child,
                    id: branch.id,
                    parent: Some((position.id, index)),
                };
            }
        }
        Ok(root)
    }
}
