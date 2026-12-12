//! Preflight and publish private Table material under the original joint Turn.
use super::{
    Admission, CellPage, PreparedPage, TableError, TableMaterial, TableOwner, TableRecord, owner,
};
use crate::basis::{
    cell::{Cell, CellId, CellLocator, CellStorage, Error, SlotBody},
    pend::initial::Handle,
};
use crate::metal::{
    memory::{
        allocator::treaty::{InitialAccess, MappedStorage, RamPurpose},
        mmu::{
            table::{self, TableId},
            treaty::TableFormat,
        },
    },
    sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

impl CellStorage {
    pub(in crate::basis::cell) fn preflight_table(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<CellId, Error> {
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.is_live() {
            return Err(Error::Occupied);
        }
        let SlotBody::Table(slot) = &state.body else {
            return Err(Error::Scope);
        };
        if slot.access.is_some() {
            return Err(Error::Scope);
        }
        self.publication_id(state)
    }

    fn publish_table(
        &'static self,
        held: &mut TurnAccess<'_>,
        owner: TableOwner,
        material: &mut Option<MappedStorage<'static>>,
    ) -> Result<Cell, Error> {
        let id = self.preflight_table(held)?;
        let material = material.take().expect("original issued table material");
        let allocation = material.id();
        let physical = material.physical();
        let (issued, mapping) = material.into_parts();
        let state = held.access(&self.0).expect("preflighted table Cell");
        let table = state.table_mut().expect("preflighted table slot");
        assert!(table.record.is_none() && table.access.is_none());
        table.record = Some(TableRecord {
            allocation: issued,
            storage: TableMaterial::Exclusive(mapping),
            owner,
        });
        state.generation = Some(id.generation);
        Ok(Cell::new(CellLocator {
            slot: self,
            id,
            allocation,
            physical,
        }))
    }
}

/// Publish the exact dedicated Cell and its private Table preparation.
/// A rejected publication returns the original unconsumed storage.
pub fn publish<F: TableFormat>(
    store: &'static table::TableStore<CellPage, F>,
    slot: &'static CellStorage,
    issuer: Handle,
    material: MappedStorage<'static>,
    mode: TurnMode,
) -> Result<TableId, (MappedStorage<'static>, TableError)> {
    if !store.accepts_layout(material.physical(), material.mapped_address()) {
        return Err((material, TableError::Layout));
    }
    let mut original = Some(material);
    let mut work = TurnWorkspace::<4>::new();
    let mut plan = work.plan();
    if let Err(error) = issuer.plan_initial_access(&mut plan) {
        return Err((
            original.take().expect("original material"),
            TableError::Material(error.into()),
        ));
    }
    slot.plan(&mut plan);
    store.plan_publication(&mut plan);
    let committed = plan.acquire(mode, |held| {
        let initial = issuer
            .initial_access(
                held,
                original.as_ref().expect("unpublished material"),
                RamPurpose::PageTable,
            )
            .map_err(|error| TableError::Material(error.into()))?;
        if initial != InitialAccess::ReadWrite {
            return Err(TableError::Scope);
        }
        let id = store.check_publication(held)?;
        let owner = owner(id);
        let cell = slot
            .publish_table(held, owner, &mut original)
            .map_err(|error| TableError::Material(error.into()))?;
        store.publish_preparation(
            held,
            id,
            PreparedPage {
                cell,
                owner,
                admission: Admission::Open,
                access: None,
            },
        );
        Ok(id)
    });
    committed
        .map_err(|error| TableError::Acquire(error.into()))
        .and_then(core::convert::identity)
        .map_err(|error| {
            (
                original.expect("failed publication preserves material"),
                error,
            )
        })
}
