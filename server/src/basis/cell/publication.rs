//! Transfer the sole disposition of an ordinary RAM Cell into its original Cage.
use super::{
    Cell, CellId, CellOrigin, CellPermit, CellSlot, Construction, Error, Handle, InitializedCell,
    LeafAuthorization, MappedStorage, Rights, TurnMode, TurnWorkspace,
};
use crate::basis::cage::{self, Directory, ObjectSlot, Published};

/// An unpublished ordinary Cell or the exact Cell returned by its original Cage.
/// The allocation stays in the original physical slot throughout the transfer.
#[must_use]
pub struct PrivateCell {
    cell: Cell,
    permit: CellPermit,
}

impl CellSlot {
    /// Construct from a spending holding for this exact allocation. Failed
    /// admission returns the original allocation and preserves the slot.
    pub fn create_private(
        &'static self,
        issuer: Handle,
        material: MappedStorage<'static>,
        mode: TurnMode,
    ) -> Result<PrivateCell, (MappedStorage<'static>, Error)> {
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        if let Err(error) = issuer.plan_initial_access(&mut plan) {
            return Err((material, error.into()));
        }
        self.plan(&mut plan);
        let mut material = Some(InitializedCell::cleared(material));
        let result = plan.acquire(mode, |held| {
            material
                .as_ref()
                .expect("unpublished allocation")
                .check_spending(issuer, held)?;
            let publication = self.preflight_ordinary(held)?;
            let input = material.take().expect("preflighted allocation");
            let (cell, permit) = input.install(self, held, publication, None, Rights::READ_WRITE);
            Ok(PrivateCell { cell, permit })
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| {
                (
                    material.expect("unpublished allocation").into_material(),
                    error,
                )
            })
    }
}

impl PrivateCell {
    pub fn id(&self) -> CellId {
        self.cell.id()
    }

    /// Move into a private construction position for ordinary Cell operations.
    /// A failed transfer returns the same disposition and original rights.
    pub fn install(
        self,
        receiver: &'static CellOrigin,
        mode: TurnMode,
    ) -> Result<CellId, (Self, Error)> {
        let reference = self.cell.reference();
        let mut original = Some(self);
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        receiver.plan_disposition(&mut plan);
        reference.slot().plan(&mut plan);
        let result = plan.acquire(mode, |held| {
            reference.check_open(held)?;
            let position = held.access(&receiver.0).expect("private Cell receiver");
            if position.is_some() {
                return Err(Error::Occupied);
            }
            *position = Some(original.take().expect("private Cell").into_construction());
            Ok(reference.id())
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("untransferred Cell"), error))
    }

    pub(super) fn new(cell: Cell, permit: CellPermit) -> Self {
        Self { cell, permit }
    }

    pub(super) fn into_construction(self) -> Construction {
        Construction {
            cell: self.cell.reference(),
            disposition: Some(self.cell),
            holding: LeafAuthorization::held(self.permit),
        }
    }

    pub fn publish_in(
        self,
        destination: Directory<'_>,
        slot: &'static ObjectSlot<Self>,
        mode: TurnMode,
    ) -> Result<Published<Self>, (Self, cage::Error)> {
        let mut original = Some(self);
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        slot.plan_publication(destination, &mut plan);
        let result = plan.acquire(mode, |held| {
            slot.publish_with(destination, held, |_| {
                Ok(original.take().expect("private Cell disposition"))
            })
        });
        result
            .map_err(cage::Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("unpublished Cell"), error))
    }
}
