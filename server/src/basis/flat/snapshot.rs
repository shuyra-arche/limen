//! A private one-Cell Flat for a live immutable Copy payload.

use crate::{
    basis::{
        cell::{CellLocator, CellPermit, CellStorage, InitializedCell},
        pend::initial::Handle,
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{ByteOffset, ByteRange, PageCount, PageSize},
};

use super::{
    Contract, Error, Flat, FlatDelete, FlatPermit, FlatRetirement, FlatRight, FlatStorage, HeldAt,
};

/// The preallocated resource owners which receive the snapshot together.
pub(in crate::basis) struct Placement {
    pub flat: &'static FlatStorage,
    pub cell: &'static CellStorage,
    pub retirement: &'static FlatRetirement,
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct Snapshot {
    slot: &'static FlatStorage,
    held: HeldAt,
    pub(in crate::basis) logical: FlatPermit,
    pub(in crate::basis) physical: CellPermit,
    pages: PageCount,
    granule: PageSize,
    pub(in crate::basis) cell: CellLocator,
    pub(in crate::basis) range: ByteRange,
    pub(in crate::basis) delete: FlatDelete,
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
        let bytes = prepared.physical().length().get();
        let granule = PageSize::new(4096).expect("base page");
        let length: u64 = length.try_into().map_err(|_| Error::Scope)?;
        if length == 0 || length > bytes || bytes % granule.get() != 0 {
            return Err(Error::Scope);
        }
        let pages = PageCount::new(bytes / granule.get());
        let full = PageOffset::new(0)
            .range(limen_treaty::model::PageCount::new(pages.get()))
            .ok_or(Error::Scope)?;
        let select = PageOffset::new(0)
            .range(limen_treaty::model::PageCount::new(
                length.div_ceil(granule.get()),
            ))
            .ok_or(Error::Scope)?;
        let range =
            ByteRange::new(ByteOffset::new(0), ByteOffset::new(length)).ok_or(Error::Scope)?;
        self.retirement.preflight_publication(held)?;
        let id = self
            .flat
            .next_identity(held.access(&self.flat.state).expect("original Flat"))?;
        let (cell, physical) = self.cell.publish_snapshot(held, authority, initialized)?;
        let reference = cell.reference();
        let turn = super::FlatTurn::new(held);
        let state = held.access(&self.flat.state).expect("preflighted Flat");
        self.flat.install(state, id, Contract::Ordinary);
        let insert = state
            .prepare(turn, full)
            .expect("empty Flat with prepaid Holding storage");
        let held_at = state.publish(turn, insert, cell);
        let flat = Flat {
            id,
            pages,
            granule,
            slot: self.flat,
        };
        let delete = self.retirement.publish(held, &flat);
        Ok(Snapshot {
            slot: self.flat,
            held: held_at,
            logical: FlatPermit {
                flat: id,
                range: select,
                right: FlatRight::Select,
            },
            physical: physical.snapshot_window(range).expect("initialized bounds"),
            pages,
            granule,
            cell: reference,
            range,
            delete,
        })
    }
}

impl Snapshot {
    pub(in crate::basis) fn flat(self) -> Flat {
        Flat {
            id: self.logical.flat,
            pages: self.pages,
            granule: self.granule,
            slot: self.slot,
        }
    }

    pub(in crate::basis) fn plan_read(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.slot.state)
            .expect("original private Flat");
        self.cell.slot().plan(plan);
    }

    pub(in crate::basis) fn check_select(
        self,
        permit: FlatPermit,
        bytes: ByteRange,
    ) -> Result<HeldAt, Error> {
        let first = PageOffset::new(bytes.start().get() / self.granule.get());
        let end = PageOffset::new(bytes.end().get().div_ceil(self.granule.get()));
        let pages = PageRange::new(first, end).ok_or(Error::Scope)?;
        permit.verify_range(self.logical.flat, pages, FlatRight::Select)?;
        Ok(self.held)
    }

    pub(in crate::basis) fn read(
        self,
        held: &mut TurnAccess<'_>,
        permit: CellPermit,
        range: ByteRange,
        output: &mut [u8],
    ) -> Result<(), Error> {
        let flat = self.flat();
        let state = flat.locked(held)?;
        state.check_open()?;
        if state.original(self.held)?.cell.id() != self.cell.id() {
            return Err(Error::Scope);
        }
        self.physical.check_snapshot(self.cell.id(), range)?;
        Ok(self.cell.read_snapshot(held, permit, range, output)?)
    }
}
