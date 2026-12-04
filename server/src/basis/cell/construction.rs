//! Join the original initialized RAM, Cell slot and first holding at publication.

use core::marker::PhantomData;

use limen_treaty::model::PhysicalRange;

use super::{
    Admission, AllocationId, Cell, CellId, CellOrigin, CellPermit, CellSlot, Construction, Error,
    Handle, LeafAuthorization, MappedStorage, Role, TurnAccess, TurnMode, TurnPlan, TurnWorkspace,
};
use crate::metal::memory::allocator::treaty::{InitialAccess, RamPurpose};

use super::{ControlRef, MaintenanceId, maintenance::Maintenance};

/// The original allocation with all private bytes initialized. The
/// actual bytes are initialized outside all ordinary Turns.
#[must_use]
pub(in crate::basis) struct InitializedCell(MappedStorage<'static>, InitialAccess);

impl InitializedCell {
    pub(in crate::basis) fn cleared(mut material: MappedStorage<'static>) -> Self {
        material.clear();
        Self(material, InitialAccess::ReadWrite)
    }

    #[cfg(limen_target)]
    pub(in crate::basis) fn copied(
        mut material: MappedStorage<'static>,
        bytes: &[u8],
    ) -> Result<Self, (MappedStorage<'static>, Error)> {
        if material.initialize_data(bytes).is_err() {
            return Err((material, Error::Scope));
        }
        Ok(Self(material, InitialAccess::ReadWrite))
    }

    pub(in crate::basis) fn physical(&self) -> PhysicalRange {
        self.0.physical()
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
    publication: super::Publication,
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
        mut material: MappedStorage<'static>,
        image: &[u8],
        mode: TurnMode,
    ) -> Result<CellId, (MappedStorage<'static>, Error)> {
        if material.initialize_image(image).is_err() {
            return Err((material, Error::Scope));
        }
        self.publish_initialized(
            slot,
            issuer,
            InitializedCell(material, InitialAccess::ReadExecute),
            mode,
        )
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
        if issuer.initial_access(held, &initialized.0, RamPurpose::Cell)? != initialized.1 {
            return Err(Error::Scope);
        }
        if held.access(&self.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let publication = slot.preflight_publication(held, Role::Ordinary)?;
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
        admission: Admission,
    ) -> (Cell, CellPermit) {
        let rights = match initialized.1 {
            InitialAccess::ReadWrite => super::Rights::READ_WRITE,
            InitialAccess::ReadExecute => super::Rights::READ_EXECUTE,
        };
        self.slot.publish_preflighted(
            held,
            self.publication,
            admission,
            initialized.into_material(),
            rights,
        )
    }

    fn assert_material(&self, initialized: &InitializedCell) {
        assert_eq!(initialized.0.id(), self.allocation);
        assert_eq!(initialized.physical(), self.physical);
    }

    fn publish_open(self, held: &mut TurnAccess<'held>, initialized: InitializedCell) -> CellId {
        self.assert_material(&initialized);
        let (cell, permit) = self.publish_material(held, initialized, Admission::Open);
        let original = cell.0;
        self.publish_construction(
            held,
            Construction {
                cell: original,
                disposition: Some(cell),
                holding: LeafAuthorization::held(permit),
            },
        );
        original.id()
    }

    #[cfg(limen_target)]
    pub(in crate::basis) fn publish_snapshot(
        self,
        held: &mut TurnAccess<'held>,
        initialized: InitializedCell,
    ) -> (Cell, CellPermit) {
        self.assert_material(&initialized);
        let (cell, permit) = self.slot.publish_preflighted(
            held,
            self.publication,
            Admission::Open,
            initialized.into_material(),
            super::Rights::READ,
        );
        self.publish_construction(
            held,
            Construction {
                cell: cell.0,
                disposition: None,
                holding: LeafAuthorization::held(permit),
            },
        );
        (cell, permit)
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
        let (cell, permit) =
            self.publish_material(held, initialized, Admission::Maintaining(maintenance));
        self.publish_construction(
            held,
            Construction {
                cell: cell.0,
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
