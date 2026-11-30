//! Join the original cleared RAM, Cell slot and first holding at publication.

use core::marker::PhantomData;

use limen_treaty::model::PhysicalRange;

use super::{
    Admission, AllocationId, Cell, CellConstruction, CellId, CellPermit, CellSlot, Construction,
    Error, Handle, LeafAuthorization, MappedStorage, Role, TurnAccess, TurnMode, TurnPlan,
    TurnWorkspace,
};
use crate::metal::memory::allocator::treaty::{InitialAccess, RamPurpose};

#[cfg(any(limen_cooperative, test))]
use super::{MaintenanceId, maintenance::PreparedInitialMaintenance};

/// The original allocation with its complete private mapping cleared. The
/// actual bytes are initialized outside all ordinary Turns.
#[must_use]
pub(in crate::basis) struct ClearedCell(MappedStorage<'static>);

impl ClearedCell {
    pub(in crate::basis) fn new(mut material: MappedStorage<'static>) -> Self {
        material.clear();
        Self(material)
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
    construction: &'static CellConstruction,
    slot: &'static CellSlot,
    id: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
    turn: PhantomData<&'held mut ()>,
}

impl CellConstruction {
    /// Publish the original cleared RAM and an independent first Read/Write
    /// holding. Failure returns the same original unpublished material.
    pub fn publish(
        &'static self,
        slot: &'static CellSlot,
        issuer: Handle,
        material: MappedStorage<'static>,
        mode: TurnMode,
    ) -> Result<CellId, (MappedStorage<'static>, Error)> {
        let mut cleared = Some(ClearedCell::new(material));
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        if let Err(error) = self.plan_initial_cell(&mut plan, slot, issuer) {
            return Err((
                cleared.expect("unpublished material").into_material(),
                error,
            ));
        }
        let publication = plan.acquire(mode, |held| {
            let ready = self.preflight_initial_cell(
                held,
                slot,
                issuer,
                cleared.as_ref().expect("unpublished material"),
            )?;
            Ok(ready.publish_open(held, cleared.take().expect("unpublished material")))
        });
        publication
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| {
                (
                    cleared.expect("unpublished material").into_material(),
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
    /// the exact cleared allocation, and both prepaid receiving positions.
    /// Nothing moves or becomes accessible in this check.
    pub(in crate::basis) fn preflight_initial_cell<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
        slot: &'static CellSlot,
        issuer: Handle,
        cleared: &ClearedCell,
    ) -> Result<PreparedInitialCell<'held>, Error> {
        let InitialAccess::ReadWrite = issuer.initial_access(held, &cleared.0, RamPurpose::Cell)?;
        if held.access(&self.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let id = slot.preflight_publication(held, Role::Ordinary)?;
        Ok(PreparedInitialCell {
            construction: self,
            slot,
            id,
            allocation: cleared.0.id(),
            physical: cleared.physical(),
            turn: PhantomData,
        })
    }
}

impl<'held> PreparedInitialCell<'held> {
    /// Exact planned identity, available to the actual receiving owner for
    /// joint request admission without exposing an uncommitted Cell.
    pub(in crate::basis) fn id(&self) -> CellId {
        self.id
    }

    fn publish_material(
        &self,
        held: &mut TurnAccess<'held>,
        cleared: ClearedCell,
        admission: Admission,
    ) -> (Cell, CellPermit) {
        self.slot.publish_preflighted(
            held,
            self.id(),
            Role::Ordinary,
            admission,
            cleared.into_material(),
        )
    }

    fn assert_material(&self, cleared: &ClearedCell) {
        assert_eq!(cleared.0.id(), self.allocation);
        assert_eq!(cleared.physical(), self.physical);
    }

    fn publish_open(self, held: &mut TurnAccess<'held>, cleared: ClearedCell) -> CellId {
        self.assert_material(&cleared);
        let (cell, permit) = self.publish_material(held, cleared, Admission::Open);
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

    /// Publish the physical half of the exact Recoverable Candidate commit.
    /// The owning Flat must already have checked its candidate placement and
    /// independent withdrawal, and must take this disposition in this Turn.
    /// The first direct byte holding is recorded but ordinary Cell admission
    /// starts closed at the initial synchronized maintenance boundary.
    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn publish_candidate(
        self,
        held: &mut TurnAccess<'held>,
        cleared: ClearedCell,
        prepared: PreparedInitialMaintenance<'held>,
    ) -> (Cell, MaintenanceId) {
        self.assert_material(&cleared);
        let id = prepared.id();
        assert_eq!(id.cell, self.id());
        let maintenance = prepared.commit(held);
        let (cell, permit) =
            self.publish_material(held, cleared, Admission::Maintaining(maintenance));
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
