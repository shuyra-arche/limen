//! Initialize original RAM and install its exact physical Cell instance.

use crate::utils::sync::treaty::TurnScope;

use metal::model::PhysicalRange;

use crate::basis::cell::{
    Admission, Cell, CellId, CellLocator, CellPermit, CellStorage, Error, GeneralMaterial,
    GeneralRecord, Generation, Handle, MappedStorage, Plot, Rights, SlotBody, State, TurnAccess,
    full_range,
};
use crate::utils::allocator::treaty::{InitialAccess, RamPurpose};

use crate::basis::{cell::care::Care, pend::HoldingIdentity};
use crate::utils::identity::treaty::LocalPosition;

/// Candidate identity in the original, still protected general slot.
/// Preflight consumes neither an instance generation nor physical material.
pub(in crate::basis) struct GeneralPublication<'held> {
    slot: &'static CellStorage,
    generation: Generation,
    _turn: TurnScope<'held>,
}

impl CellStorage {
    /// Publish the initialized immutable material directly to its private
    /// Flat. The caller preflights the Flat, Slot and return position
    /// in this same Turn; no first physical holding is installed here.
    pub(in crate::basis) fn publish_snapshot(
        &'static self,
        held: &mut TurnAccess<'_>,
        issuer: Handle,
        initialized: &mut Option<InitializedCell>,
    ) -> Result<(Cell, CellPermit), Error> {
        initialized
            .as_ref()
            .expect("unpublished snapshot")
            .check_spending(issuer, held)?;
        let publication = self.preflight_general(held)?;
        Ok(initialized.take().expect("preflighted snapshot").install(
            held,
            publication,
            None,
            Rights::READ,
        ))
    }

    /// The fixed slot category is checked separately by the original publisher.
    pub(in crate::basis::cell) fn publication_id(&self, state: &State) -> Result<CellId, Error> {
        if state.is_live() {
            return Err(Error::Occupied);
        }
        let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
        Ok(CellId {
            slot: core::ptr::from_ref(self).addr(),
            generation,
        })
    }

    pub(in crate::basis::cell) fn preflight_general<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
    ) -> Result<GeneralPublication<'held>, Error> {
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.is_live() {
            return Err(Error::Occupied);
        }
        let SlotBody::General(slot) = &state.body else {
            return Err(Error::Scope);
        };
        if !slot.uses.is_empty() {
            return Err(Error::Scope);
        }
        Ok(GeneralPublication {
            slot: self,
            generation: self.publication_id(state)?.generation,
            _turn: TurnScope::new(held),
        })
    }
}

impl<'held> GeneralPublication<'held> {
    pub(in crate::basis::cell) fn id(&self) -> CellId {
        CellId {
            slot: core::ptr::from_ref(self.slot).addr(),
            generation: self.generation,
        }
    }

    /// The only general instance installation, shared by initial construction
    /// and conversion. Converted material has no new first-access grant.
    pub(in crate::basis::cell) fn install_general(
        self,
        held: &mut TurnAccess<'held>,
        allocation: Plot,
        storage: GeneralMaterial,
        maintenance: Option<HoldingIdentity>,
    ) -> Cell {
        let state = held.access(&self.slot.0).expect("preflighted general Cell");
        let id = self.id();
        assert_eq!(self.slot.publication_id(state), Ok(id));
        let physical = allocation.physical();
        if let GeneralMaterial::Retained(mapping) = &storage {
            assert_eq!(mapping.physical(), physical);
        }
        let reference = CellLocator {
            slot: self.slot,
            id,
            allocation: allocation.id(),
            physical,
        };
        let general = state.general_mut().expect("preflighted general slot");
        assert!(general.record.is_none() && general.uses.is_empty());
        general.record = Some(GeneralRecord {
            plot: allocation,
            storage,
            admission: LocalPosition {
                generation: maintenance.map(|_| Generation::FIRST),
                audience: (),
                state: maintenance.map_or(Admission::Open, |control| {
                    Admission::Maintaining(Care::initial(control))
                }),
            },
        });
        state.generation = Some(id.generation);
        Cell::new(reference)
    }
}

/// The original allocation with all private bytes initialized. The
/// actual bytes are initialized outside all general Turns.
#[must_use]
pub(in crate::basis) struct InitializedCell(MappedStorage<'static>, InitialAccess);

impl InitializedCell {
    pub(in crate::basis) fn cleared(mut material: MappedStorage<'static>) -> Self {
        material.clear();
        Self(material, InitialAccess::ReadWrite)
    }

    pub(in crate::basis) fn copied(
        mut material: MappedStorage<'static>,
        bytes: &[u8],
    ) -> Result<Self, (MappedStorage<'static>, Error)> {
        if material.initialize_data(bytes).is_err() {
            return Err((material, Error::Scope));
        }
        Ok(Self(material, InitialAccess::ReadWrite))
    }

    pub(in crate::basis::cell) fn image(
        mut material: MappedStorage<'static>,
        image: &[u8],
    ) -> Result<Self, (MappedStorage<'static>, Error)> {
        if material.initialize_image(image).is_err() {
            return Err((material, Error::Scope));
        }
        Ok(Self(material, InitialAccess::ReadExecute))
    }

    pub(in crate::basis::cell) fn rights(&self) -> Rights {
        match self.1 {
            InitialAccess::ReadWrite => Rights::READ_WRITE,
            InitialAccess::ReadExecute => Rights::READ_EXECUTE,
        }
    }

    pub(in crate::basis) fn physical(&self) -> PhysicalRange {
        self.0.physical()
    }

    pub(in crate::basis::cell) fn check_spending(
        &self,
        issuer: Handle,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if issuer.initial_access(held, &self.0, RamPurpose::Cell)? != self.1 {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(in crate::basis::cell) fn install<'held>(
        self,
        held: &mut TurnAccess<'held>,
        publication: GeneralPublication<'held>,
        maintenance: Option<HoldingIdentity>,
        rights: Rights,
    ) -> (Cell, CellPermit) {
        let (allocation, mapping) = self.into_material().into_parts();
        let cell = publication.install_general(
            held,
            allocation,
            GeneralMaterial::Retained(mapping.into_retained()),
            maintenance,
        );
        let permit = CellPermit {
            cell: cell.reference(),
            range: full_range(cell.physical()),
            rights,
            audience: None,
        };
        (cell, permit)
    }

    /// Hand back complete, unpublished material after failed admission.
    pub(in crate::basis) fn into_material(self) -> MappedStorage<'static> {
        self.0
    }
}
