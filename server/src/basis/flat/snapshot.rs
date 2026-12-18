//! A private one-Cell Flat for a live immutable Copy payload.

use crate::{
    basis::{
        cell::{CellPermit, CellStorage, InitializedCell},
        pend::initial::Handle,
    },
    utils::{
        identity::treaty::Key,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{ByteOffset, ByteRange, PageSize},
};

use super::{Error, Flat, FlatDelete, FlatPermit, FlatRetirement, FlatRight, FlatStorage, HeldAt};

#[cfg(test)]
#[path = "../../../tests/basis/flat/snapshot.rs"]
mod tests;

const GRANULE: PageSize = PageSize::new(4096).expect("base page");

/// The preallocated resource owners which receive the snapshot together.
pub(in crate::basis) struct Placement {
    pub flat: &'static FlatStorage,
    pub cell: &'static CellStorage,
    pub retirement: &'static FlatRetirement,
}

/// The exact private Slot, original READ ceiling and independent DELETE
/// duty. Only publication can establish this immutable relationship.
#[derive(Clone, Copy)]
pub(in crate::basis) struct Snapshot {
    // SELECT uses the delivered result without acquiring the Flat. Keep
    // its actual local issue. The only placement starts at page zero,
    // and the independent DELETE duty already names the Flat generation.
    slot: Key<()>,
    physical: CellPermit,
    delete: FlatDelete,
}

impl Placement {
    pub(in crate::basis) fn plan(
        &self,
        plan: &mut TurnPlan<'_, '_>,
        authority: Handle,
    ) -> Result<(), Error> {
        plan.insert(&self.flat.state)
            .expect("original private Flat");
        self.retirement.plan_publication(plan);
        authority.plan_initial_access(plan)?;
        self.cell.plan(plan);
        Ok(())
    }

    pub(in crate::basis) fn publish<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        authority: Handle,
        initialized: &mut Option<InitializedCell>,
        length: usize,
    ) -> Result<Snapshot, Error> {
        let prepared = initialized.as_ref().expect("unpublished snapshot");
        let bytes = prepared.physical().length();
        let length: u64 = length.try_into().map_err(|_| Error::Scope)?;
        if length == 0 || length > bytes.get() || bytes.get() % GRANULE.get() != 0 {
            return Err(Error::Scope);
        }
        let pages = GRANULE.covering(bytes);
        let full = PageOffset::new(0)
            .range(limen_treaty::model::PageCount::new(pages.get()))
            .ok_or(Error::Scope)?;
        let range =
            ByteRange::new(ByteOffset::new(0), ByteOffset::new(length)).ok_or(Error::Scope)?;
        self.retirement.preflight_publication(held)?;
        let id = held
            .access(&self.flat.state)
            .expect("original Flat")
            .next_identity(self.flat)?;
        let (cell, physical) = self.cell.publish_snapshot(held, authority, initialized)?;
        let turn = super::TurnScope::new(held);
        let flat = Flat {
            id,
            pages,
            granule: GRANULE,
        };
        let delete = flat.install(held, self.retirement, None);
        let state = held.access(&self.flat.state).expect("preflighted Flat");
        let insert = state
            .prepare(turn, full)
            .expect("empty Flat with prepaid Slot storage");
        let held_at = state.publish(turn, insert, cell);
        Ok(Snapshot {
            slot: held_at.local().1,
            physical: physical.snapshot_window(range).expect("initialized bounds"),
            delete,
        })
    }

    pub(in crate::basis) fn plan_read(&self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.flat.state)
            .expect("original private Flat");
        self.cell.plan(plan);
    }

    pub(in crate::basis) fn flat(&self, snapshot: &Snapshot) -> Result<Flat, Error> {
        if !core::ptr::eq(snapshot.delete.flat().storage(), self.flat)
            || !snapshot.delete.names(self.retirement)
            || !snapshot
                .physical
                .snapshot_slice()
                .cell
                .names_storage(self.cell)
        {
            return Err(Error::Gone);
        }
        let length = snapshot.physical.allocation_length();
        Ok(Flat {
            id: snapshot.delete.flat(),
            pages: GRANULE.covering(length),
            granule: GRANULE,
        })
    }

    pub(in crate::basis) fn read(
        &self,
        held: &mut TurnAccess<'_>,
        snapshot: &Snapshot,
        permit: CellPermit,
        range: ByteRange,
        output: &mut [u8],
    ) -> Result<(), Error> {
        let flat = self.flat(snapshot)?;
        let state = flat.locked(held)?;
        state.check_open()?;
        let cell = state.original(snapshot.held())?.cell.reference();
        snapshot.physical.check_snapshot(cell.id(), range)?;
        Ok(cell.read_snapshot(held, permit, range, output)?)
    }
}

fn pages(bytes: ByteRange) -> PageRange {
    let first = PageOffset::new(bytes.start().get() / GRANULE.get());
    let end = PageOffset::new(bytes.end().get().div_ceil(GRANULE.get()));
    PageRange::new(first, end).expect("nonempty admitted interval")
}

impl Snapshot {
    fn held(&self) -> HeldAt {
        HeldAt::at(self.delete.flat(), (PageOffset::new(0), self.slot))
    }

    pub(in crate::basis) fn delete(&self) -> FlatDelete {
        self.delete
    }

    pub(in crate::basis) fn physical(&self) -> CellPermit {
        self.physical
    }

    /// This private Flat is immutable. SELECT covers exactly the pages
    /// containing the published bytes, including a partial final page.
    pub(in crate::basis) fn select(&self) -> FlatPermit {
        FlatPermit {
            flat: self.delete.flat(),
            range: pages(self.physical.snapshot_slice().bytes),
            right: FlatRight::Select,
        }
    }

    pub(in crate::basis) fn check_select(
        self,
        permit: FlatPermit,
        bytes: ByteRange,
    ) -> Result<HeldAt, Error> {
        if !self.physical.snapshot_slice().bytes.covers(bytes) {
            return Err(Error::Scope);
        }
        let at = self.held();
        permit.verify(at, pages(bytes), FlatRight::Select)?;
        Ok(at)
    }
}
