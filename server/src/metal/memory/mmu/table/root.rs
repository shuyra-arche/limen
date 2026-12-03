//! Ownership and exposure of an original root in its material Turn.
use super::{
    Exposure, TableError, TableFormat, TableId, TableMaterial, TablePage, TableStore, TurnMode,
};
#[cfg(limen_cooperative)]
use super::{Node, Retirement};
#[cfg(limen_cooperative)]
use limen_treaty::model::PhysicalAddress;

/// The unique original root of a frozen tree. The TableStore retains the
/// physical material throughout native use and retirement.
#[must_use]
pub struct Root<M: TableMaterial, F: TableFormat> {
    pub(in crate::metal::memory::mmu) table: &'static TableStore<M, F>,
    id: TableId,
}

/// A protected observation of one exact frozen root. This borrows no native
/// control. Binding must still own the same original root identity.
#[cfg(limen_cooperative)]
pub struct RootAddress {
    id: TableId,
    physical: PhysicalAddress,
}

#[cfg(limen_cooperative)]
impl RootAddress {
    pub fn physical(&self) -> PhysicalAddress {
        self.physical
    }

    pub(in crate::metal::memory::mmu) fn matches(&self, id: TableId) -> bool {
        self.id == id
    }
}

impl<M: TableMaterial, F: TableFormat> Root<M, F> {
    pub fn id(&self) -> TableId {
        self.id
    }

    /// Read the physical address under the original table and material Turns.
    #[cfg(limen_cooperative)]
    pub fn observe_address(&self, mode: TurnMode) -> Result<RootAddress, TableError<M::Error>> {
        self.table.with_node(self.id, mode, |node, _| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if !matches!(page.exposure, Exposure::Root(_)) {
                return Err(TableError::State);
            }
            Ok(RootAddress {
                id: self.id,
                physical: page.physical().start(),
            })
        })
    }

    /// Run the actual format's root preparation under the original material
    /// protection. Only a successful preparation commits the frozen owner.
    pub(in crate::metal::memory::mmu) fn freeze<R, E: From<TableError<M::Error>>>(
        table: &'static TableStore<M, F>,
        id: TableId,
        levels: usize,
        mode: TurnMode,
        freeze: impl FnOnce(&mut TablePage<M, F>, &mut M::Turn<'_>) -> Result<R, E>,
    ) -> Result<(Self, R), E> {
        if table.level.checked_add(1) != Some(levels) {
            return Err(TableError::Layout.into());
        }
        let prepared =
            table.with_node(id, mode, |node, held| Ok(freeze(node.private()?, held)))??;
        Ok((Self { table, id }, prepared))
    }

    /// # Safety
    /// Exclude every current or future use, edit and walk of this root. The
    /// supplied borrow value must denote absence of a retained branch.
    #[cfg(limen_cooperative)]
    pub(in crate::metal::memory::mmu) unsafe fn retire_original(
        self,
        no_borrow: F::RootBorrow,
        mode: TurnMode,
    ) -> Result<Retirement<M, F>, (Self, TableError<M::Error>)> {
        let result = self.table.with_node(self.id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            unsafe { page.thaw_root(held, no_borrow, Exposure::Retiring(self.id)) }
        });
        match result {
            Ok(()) => Ok(Retirement::new(self.table, self.id)),
            Err(error) => Err((self, error)),
        }
    }
}

impl<M: TableMaterial, F: TableFormat> TablePage<M, F> {
    pub(in crate::metal::memory::mmu) fn freeze_root(
        &mut self,
        held: &mut M::Turn<'_>,
        borrow: F::RootBorrow,
    ) -> Result<(), TableError<M::Error>> {
        if !self.initialized || self.exposure != Exposure::Private {
            return Err(TableError::State);
        }
        self.material.freeze(held).map_err(TableError::Material)?;
        self.exposure = Exposure::Root(borrow);
        Ok(())
    }
    /// # Safety
    /// The actual usage owner has excluded all hardware walks and edits. Any
    /// borrowed descriptor must be detached under this same material Turn.
    pub(in crate::metal::memory::mmu) unsafe fn thaw_root(
        &mut self,
        held: &mut M::Turn<'_>,
        original: F::RootBorrow,
        next: Exposure<F::RootBorrow>,
    ) -> Result<(), TableError<M::Error>> {
        if self.exposure != Exposure::Root(original) {
            return Err(TableError::State);
        }
        unsafe { self.material.thaw(held) }.map_err(TableError::Material)?;
        self.exposure = next;
        Ok(())
    }
}
