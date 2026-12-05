//! Join the original initialized RAM, Cell slot and first holding at publication.

use core::marker::PhantomData;

use limen_treaty::model::PhysicalRange;

use super::{
    Admission, Allocation, AllocationId, Cell, CellId, CellOrigin, CellPermit, CellRef, CellSlot,
    Construction, Error, Generation, Handle, LeafAuthorization, MappedStorage, OrdinaryMaterial,
    OrdinaryRecord, RetainedRange, Rights, SlotBody, State, TurnAccess, TurnMode, TurnPlan,
    TurnWorkspace, full_range,
};
use crate::metal::memory::allocator::treaty::{InitialAccess, RamPurpose};

use super::{ControlRef, MaintenanceId, maintenance::Maintenance};

/// Candidate identity in the original, still protected ordinary slot.
/// Preflight consumes neither an instance generation nor physical material.
#[derive(Clone, Copy)]
pub(super) struct OrdinaryPublication<'held> {
    turn: PhantomData<&'held mut ()>,
    pub(super) id: CellId,
}

impl CellSlot {
    /// Publish the initialized immutable material directly to its private
    /// Flat. The caller preflights the Flat, Holding and return position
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
        let publication = self.preflight_ordinary(held)?;
        Ok(initialized.take().expect("preflighted snapshot").install(
            self,
            held,
            publication,
            None,
            Rights::READ,
        ))
    }

    /// The fixed slot category is checked separately by the original publisher.
    pub(super) fn publication_id(&self, state: &State) -> Result<CellId, Error> {
        if state.is_live() {
            return Err(Error::Occupied);
        }
        let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
        Ok(CellId {
            slot: core::ptr::from_ref(self).addr(),
            generation,
        })
    }

    pub(super) fn preflight_ordinary<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
    ) -> Result<OrdinaryPublication<'held>, Error> {
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.is_live() {
            return Err(Error::Occupied);
        }
        let SlotBody::Ordinary(slot) = &state.body else {
            return Err(Error::Scope);
        };
        if !slot.accesses.is_empty() {
            return Err(Error::Scope);
        }
        Ok(OrdinaryPublication {
            turn: PhantomData,
            id: self.publication_id(state)?,
        })
    }

    /// The only ordinary instance installation, shared by initial construction
    /// and conversion. Converted material has no new first-access grant.
    pub(super) fn install_ordinary<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
        publication: OrdinaryPublication<'held>,
        allocation: Allocation,
        storage: RetainedRange<'static>,
        maintenance: Option<Maintenance>,
    ) -> Cell {
        let id = publication.id;
        let state = held.access(&self.0).expect("preflighted ordinary Cell");
        assert_eq!(self.publication_id(state), Ok(id));
        let physical = allocation.physical();
        assert_eq!(storage.physical(), physical);
        let reference = CellRef {
            slot: self,
            id,
            allocation: allocation.id(),
            physical,
        };
        let ordinary = state.ordinary_mut().expect("preflighted ordinary slot");
        assert!(ordinary.record.is_none() && ordinary.accesses.is_empty());
        if let Some(round) = maintenance {
            assert_eq!(round.id.cell, id);
        }
        ordinary.record = Some(OrdinaryRecord {
            allocation,
            storage: OrdinaryMaterial::Retained(storage),
            admission: maintenance.map_or(Admission::Open, Admission::Maintaining),
            last_maintenance: maintenance.map(|_| Generation::FIRST),
        });
        state.generation = Some(id.generation);
        Cell::new(reference)
    }
}

/// The original allocation with all private bytes initialized. The
/// actual bytes are initialized outside all ordinary Turns.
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

    pub(super) fn image(
        mut material: MappedStorage<'static>,
        image: &[u8],
    ) -> Result<Self, (MappedStorage<'static>, Error)> {
        if material.initialize_image(image).is_err() {
            return Err((material, Error::Scope));
        }
        Ok(Self(material, InitialAccess::ReadExecute))
    }

    pub(super) fn rights(&self) -> Rights {
        match self.1 {
            InitialAccess::ReadWrite => Rights::READ_WRITE,
            InitialAccess::ReadExecute => Rights::READ_EXECUTE,
        }
    }

    pub(in crate::basis) fn physical(&self) -> PhysicalRange {
        self.0.physical()
    }

    pub(super) fn check_spending(
        &self,
        issuer: Handle,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if issuer.initial_access(held, &self.0, RamPurpose::Cell)? != self.1 {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(super) fn install<'held>(
        self,
        slot: &'static CellSlot,
        held: &mut TurnAccess<'held>,
        publication: OrdinaryPublication<'held>,
        maintenance: Option<Maintenance>,
        rights: Rights,
    ) -> (Cell, CellPermit) {
        let (allocation, mapping) = self.into_material().into_parts();
        let cell = slot.install_ordinary(
            held,
            publication,
            allocation,
            mapping.into_retained(),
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

/// Checked original material, receiving position and fresh exact CellId,
/// all protected by the same joint Turn until publication.
pub(in crate::basis) struct PreparedInitialCell<'held> {
    construction: &'static CellOrigin,
    slot: &'static CellSlot,
    publication: OrdinaryPublication<'held>,
    allocation: AllocationId,
    physical: PhysicalRange,
    turn: PhantomData<&'held mut ()>,
}

impl CellOrigin {
    /// Publish the original cleared RAM and an independent first Read/Write
    /// holding. Failure returns the same original unpublished material.
    pub fn publish(
        &'static self,
        slot: &'static CellSlot,
        issuer: Handle,
        material: MappedStorage<'static>,
        mode: TurnMode,
    ) -> Result<CellId, (MappedStorage<'static>, Error)> {
        self.publish_initialized(slot, issuer, InitializedCell::cleared(material), mode)
    }

    /// Publish an initialized ordinary image with an original Read/Execute
    /// holding. Remaining bytes are zero. The issuing spending position must
    /// also have the executable ceiling for this exact allocation.
    pub fn publish_image(
        &'static self,
        slot: &'static CellSlot,
        issuer: Handle,
        material: MappedStorage<'static>,
        image: &[u8],
        mode: TurnMode,
    ) -> Result<CellId, (MappedStorage<'static>, Error)> {
        self.publish_initialized(slot, issuer, InitializedCell::image(material, image)?, mode)
    }

    fn publish_initialized(
        &'static self,
        slot: &'static CellSlot,
        issuer: Handle,
        input: InitializedCell,
        mode: TurnMode,
    ) -> Result<CellId, (MappedStorage<'static>, Error)> {
        let mut initialized = Some(input);
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        if let Err(error) = self.plan_initial_cell(&mut plan, slot, issuer) {
            return Err((
                initialized.expect("unpublished material").into_material(),
                error,
            ));
        }
        let publication = plan.acquire(mode, |held| {
            let ready = self.preflight_initial_cell(
                held,
                slot,
                issuer,
                initialized.as_ref().expect("unpublished material"),
            )?;
            Ok(ready.publish_open(held, initialized.take().expect("unpublished material")))
        });
        publication
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| {
                (
                    initialized.expect("unpublished material").into_material(),
                    error,
                )
            })
    }

    /// Plan the original issuing root, actual Allowance and both Cell
    /// owners. The caller may join the real receiving Flat to this Turn.
    pub(in crate::basis) fn plan_initial_cell(
        &'static self,
        plan: &mut TurnPlan<'_, '_>,
        slot: &'static CellSlot,
        issuer: Handle,
    ) -> Result<(), Error> {
        issuer.plan_initial_access(plan)?;
        slot.plan(plan);
        plan.insert(&self.0).expect("original construction");
        Ok(())
    }

    /// Check the live original spending holding and its actual RAM limit,
    /// the exact initialized allocation, and both prepaid receiving positions.
    /// Nothing moves or becomes accessible in this check.
    pub(in crate::basis) fn preflight_initial_cell<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
        slot: &'static CellSlot,
        issuer: Handle,
        initialized: &InitializedCell,
    ) -> Result<PreparedInitialCell<'held>, Error> {
        initialized.check_spending(issuer, held)?;
        if held.access(&self.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let publication = slot.preflight_ordinary(held)?;
        Ok(PreparedInitialCell {
            construction: self,
            slot,
            publication,
            allocation: initialized.0.id(),
            physical: initialized.physical(),
            turn: PhantomData,
        })
    }
}

impl<'held> PreparedInitialCell<'held> {
    /// Exact planned identity, available to the actual receiving owner for
    /// joint request admission without exposing an uncommitted Cell.
    pub(in crate::basis) fn id(&self) -> CellId {
        self.publication.id
    }

    fn publish_material(
        &self,
        held: &mut TurnAccess<'held>,
        initialized: InitializedCell,
        maintenance: Option<Maintenance>,
        rights: Rights,
    ) -> (Cell, CellPermit) {
        initialized.install(self.slot, held, self.publication, maintenance, rights)
    }

    fn assert_material(&self, initialized: &InitializedCell) {
        assert_eq!(initialized.0.id(), self.allocation);
        assert_eq!(initialized.physical(), self.physical);
    }

    fn publish_open(self, held: &mut TurnAccess<'held>, initialized: InitializedCell) -> CellId {
        self.assert_material(&initialized);
        let rights = initialized.rights();
        let (cell, permit) = self.publish_material(held, initialized, None, rights);
        let id = cell.id();
        self.publish_construction(
            held,
            super::PrivateCell::new(cell, permit).into_construction(),
        );
        id
    }

    /// Publish the physical half of the exact Recoverable Candidate commit.
    /// The owning Flat must already have checked its candidate placement and
    /// independent withdrawal, and must take this disposition in this Turn.
    /// The first direct byte holding is recorded but ordinary Cell admission
    /// starts closed at the initial synchronized maintenance boundary.
    pub(in crate::basis) fn publish_candidate(
        self,
        held: &mut TurnAccess<'held>,
        initialized: InitializedCell,
        control: ControlRef,
    ) -> (Cell, MaintenanceId) {
        self.assert_material(&initialized);
        let maintenance = Maintenance::initial(self.id(), control);
        let id = maintenance.id;
        let rights = initialized.rights();
        let (cell, permit) = self.publish_material(held, initialized, Some(maintenance), rights);
        self.publish_construction(
            held,
            Construction {
                cell: cell.reference(),
                disposition: None,
                holding: LeafAuthorization::held(permit),
            },
        );
        (cell, id)
    }

    fn publish_construction(&self, held: &mut TurnAccess<'held>, value: Construction) {
        let position = held
            .access(&self.construction.0)
            .expect("preflighted construction");
        assert!(position.is_none());
        *position = Some(value);
    }
}
