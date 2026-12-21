//! Preflight and publish private Table material under the original joint Turn.
use super::{CellPage, PreparedPage, TableError, TableMaterial, TableRecord};
use crate::basis::{
    cell::CellId,
    material::{CellLocator, CellStorage, Disposition, Error, SlotBody},
    pend::initial::Handle,
};
use {
    crate::utils::{
        allocator::treaty::{InitialAccess, MappedStorage, RamPurpose},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
    metal::memory::mmu::{
        table::{self, TableId},
        treaty::TableFormat,
    },
};

impl CellStorage {
    pub(in crate::basis::material) fn preflight_table(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<CellId, Error> {
        let position = held.access(&self.0).ok_or(Error::Scope)?;
        if position.is_live() {
            return Err(Error::Occupied);
        }
        if !matches!(position.state, SlotBody::Table(None)) {
            return Err(Error::Scope);
        }
        self.publication_id(position)
    }

    fn publish_table(
        &'static self,
        held: &mut TurnAccess<'_>,
        owner: TableId,
        material: &mut Option<MappedStorage<'static>>,
    ) -> Result<Disposition, Error> {
        let id = self.preflight_table(held)?;
        let material = material.take().expect("original issued table material");
        let allocation = material.id();
        let physical = material.physical();
        let (issued, mapping) = material.into_parts();
        let state = held.access(&self.0).expect("preflighted table Cell");
        let table = state.table_mut().expect("preflighted table slot");
        assert!(table.is_none());
        *table = Some(TableRecord {
            allocation: issued,
            storage: TableMaterial::Exclusive(mapping, None),
            owner,
        });
        state.issue(id.generation);
        Ok(Disposition::new(CellLocator::new(
            self,
            id.generation,
            allocation,
            physical,
        )))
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
        let cell = slot
            .publish_table(held, id, &mut original)
            .map_err(|error| TableError::Material(error.into()))?;
        store.publish_preparation(
            held,
            id,
            PreparedPage {
                cell,
                owner: id,
                closed: false,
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
