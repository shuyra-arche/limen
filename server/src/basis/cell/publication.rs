//! Transfer the sole disposition of an ordinary RAM Cell into its original Cage.
use super::{
    AccessRequest, ByteRange, Cell, CellId, CellOrigin, CellPermit, CellReturn, CellSlot,
    Construction, Error, Handle, InitializedCell, LeafAuthorization, MappedStorage, Rights,
    TurnMode, TurnWorkspace,
};
use crate::basis::{
    cage::{Directory, ObjectSlot, Published},
    pend::{BranchRevoker, DirectSlot, HoldingAccess},
};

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

    /// End this exact private or returned Cell's disposition, without
    /// installing a new physical access grant. The prepaid return receiver
    /// retains the original Cell until all accesses and the refund settle.
    /// A rejected handoff preserves the complete original private object.
    pub fn release(
        self,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<(), (Self, Error)> {
        let reference = self.cell.reference();
        let mut original = Some(self);
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        reference.slot().plan(&mut plan);
        receiver.plan(&mut plan);
        let result = plan.acquire(mode, |held| {
            receiver.check_empty(held)?;
            reference.check_open(held)?;
            original
                .as_ref()
                .expect("original Cell")
                .cell
                .shut_disposition(held)?;
            let Self { cell, .. } = original.take().expect("preflighted Cell");
            receiver.receive(held, cell);
            Ok(())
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

    /// Publish the actual Cell together with an independent return slot.
    /// Neither the directory nor the return reservation is visible alone.
    pub fn publish_in(
        self,
        destination: Directory<'_>,
        slot: &'static ObjectSlot<CellObject>,
        returning: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<Published<CellObject>, (Self, Error)> {
        let reference = self.cell.reference();
        let mut original = Some(self);
        let mut workspace = TurnWorkspace::<6>::new();
        let mut plan = workspace.plan();
        slot.plan_publication(destination, &mut plan);
        returning.plan(&mut plan);
        reference.slot().plan(&mut plan);
        let result = plan.acquire(mode, |held| {
            slot.publish_with(destination, held, |held| {
                reference.check_open(held)?;
                original
                    .as_mut()
                    .expect("private Cell disposition")
                    .cell
                    .prepay_return(held, returning)?;
                Ok::<_, Error>(CellObject {
                    private: original.take().expect("private Cell disposition"),
                })
            })
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("unpublished Cell"), error))
    }
}

/// The actual shared Cell's original custody and prepaid exit. Moving this
/// value from its Cage to the successor preserves the exact reservation.
/// It cannot be copied or reconstructed from an object or Cell locator.
#[must_use]
pub struct CellObject {
    private: PrivateCell,
}

impl CellObject {
    pub fn id(&self) -> CellId {
        self.private.id()
    }

    /// After the original Cage returned this object, recover private
    /// disposition and end its now unnecessary shared return reservation.
    pub fn into_private(mut self, mode: TurnMode) -> Result<PrivateCell, (Self, Error)> {
        let returning = self.private.cell.returning.expect("prepaid Cell return");
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        returning.plan(&mut plan);
        let result = plan.acquire(mode, |held| self.private.cell.cancel_return(held));
        match result
            .map_err(Error::from)
            .and_then(core::convert::identity)
        {
            Ok(()) => Ok(self.private),
            Err(error) => Err((self, error)),
        }
    }

    /// The returned object uses its own prepaid slot, even if ordinary
    /// receiving capacity is exhausted or the original Cage is retired.
    pub fn release(self, mode: TurnMode) -> Result<(), (Self, Error)> {
        let reference = self.private.cell.reference();
        let returning = self.private.cell.returning.expect("prepaid Cell return");
        let mut original = Some(self);
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        reference.slot().plan(&mut plan);
        returning.plan(&mut plan);
        let result = plan.acquire(mode, |held| {
            returning.check_reserved(held, reference.id())?;
            original
                .as_ref()
                .expect("original Cell object")
                .private
                .cell
                .shut_disposition(held)?;
            let original = original.take().expect("preflighted Cell object");
            returning.receive_reserved(held, original.private.cell);
            Ok(())
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("untransferred Cell object"), error))
    }
}

impl Published<CellObject> {
    /// Issue a shared access constraint from the exact resident Cell.
    /// The immutable range and audience are part of the Pend, not a new
    /// copyable grant source. The original Cell remains in this Cage.
    pub fn issue_access(
        &self,
        receiver: &'static DirectSlot<CellPermit>,
        range: ByteRange,
        request: AccessRequest,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<CellPermit>, BranchRevoker), Error> {
        let mut discovery = TurnWorkspace::<1>::new();
        let mut plan = discovery.plan();
        self.plan_custody(&mut plan);
        let cell = plan.acquire(mode, |held| {
            Ok::<_, Error>(self.resident(held)?.private.cell.reference())
        })??;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        self.plan_custody(&mut plan);
        self.origin().plan(&mut plan);
        cell.slot().plan(&mut plan);
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let original = &self.resident(held)?.private;
            if original.cell.id() != cell.id()
                || !original.permit.range.covers(range)
                || !original.permit.rights.covers(request.rights)
            {
                return Err(Error::Scope);
            }
            let permit = CellPermit {
                cell,
                range,
                rights: request.rights,
                audience: request.audience,
            };
            cell.check_open(held)?;
            Ok(self.origin().issue(held, receiver, permit)?)
        })?
    }
}
