//! Connect private table pages by their complete native prefixes.
//! A caller supplies the original stores and generations for just one tree.
use super::{InternalAddress, InternalFormat, Path};
use crate::memory::mmu::{
    internal::OwnedTable,
    table::{TableError, TableId},
    treaty::TableMaterial,
};

/// A table's representative address, its resident store and exact generation.
/// The root has prefix zero, including for an independently owned upper tree.
type Node<M> = (u64, &'static OwnedTable<M>, TableId);

/// Preflight the whole shape before linking the first edge. Each individual
/// link commits under the original parent/child Turns. A material failure
/// leaves earlier links in the caller's private tree for ordinary retirement.
/// The iterator must replay the same resident node directory throughout.
pub fn link<M: TableMaterial>(
    format: InternalFormat,
    nodes: impl Iterator<Item = Node<M>> + Clone,
    mode: M::Mode,
) -> Result<TableId, TableError<M::Error>> {
    let top = format.levels() - 1;
    let parent = |base, level: usize| {
        let path = Path::new(format, InternalAddress::new(base)).map_err(|_| TableError::Layout)?;
        if path.base(level) != Some(base) {
            return Err(TableError::Layout);
        }
        let (_, store, id) = nodes
            .clone()
            .find(|(prefix, store, _)| {
                store.level == level + 1 && path.base(store.level) == Some(*prefix)
            })
            .ok_or(TableError::Layout)?;
        Ok((store, id, path.indices()[level + 1]))
    };
    let mut root = None;
    for (base, store, id) in nodes.clone() {
        if store.format != format || store.level > top {
            return Err(TableError::Layout);
        }
        if nodes
            .clone()
            .filter(|(prefix, other, other_id)| {
                (store.level == other.level && *prefix == base)
                    || *other_id == id
                    || core::ptr::eq(store, *other)
            })
            .count()
            != 1
        {
            return Err(TableError::Occupied);
        }
        store.material(id)?;
        if store.level == top {
            if base != 0 || root.replace(id).is_some() {
                return Err(TableError::Layout);
            }
        } else {
            parent(base, store.level)?;
        }
    }
    let root = root.ok_or(TableError::Layout)?;
    for level in 0..top {
        for (base, child, child_id) in nodes.clone().filter(|(_, table, _)| table.level == level) {
            let (store, id, index) = parent(base, level)?;
            store.link_child(id, index, child, child_id, mode)?;
        }
    }
    Ok(root)
}
