//! Transfer the sole disposition of an general RAM Cell into its original Cage.
/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());

use crate::basis::cell::{
    ByteRange, CareId, Cell, CellId, CellLocator, CellPermit, CellReturn, CellStorage, Error,
    Handle, InitializedCell, MappedStorage, Rights, TurnAccess, TurnMode, TurnPlan, TurnWorkspace,
    UseRequest, care::Care,
};
use crate::basis::pend::HoldingIdentity;
use crate::basis::{
    cage::{Directory, ObjectSlot, Published},
    pend::{BranchRevoker, HoldingAccess, RootRef, RootSupply},
};

/// An unpublished general Cell or the exact Cell returned by its original Cage.
/// The allocation stays in the original physical slot throughout the transfer.
#[must_use]
pub struct PrivateCell {
    cell: Cell,
    permit: CellPermit,
}

impl CellStorage {
    /// Construct from a spending holding for this exact allocation. Failed
    /// admission returns the original allocation and preserves the slot.
    pub fn create_private(
        &'static self,
        issuer: Handle,
        material: MappedStorage<'static>,
        mode: TurnMode,
    ) -> Result<PrivateCell, (MappedStorage<'static>, Error)> {
        self.create_initialized(issuer, material, None, mode)
    }

    /// Construct private executable RAM with the exact original spending
    /// ceiling. The image and its zeroed tail never acquire a write grant.
    pub fn create_private_image(
        &'static self,
        issuer: Handle,
        material: MappedStorage<'static>,
        image: &[u8],
        mode: TurnMode,
    ) -> Result<PrivateCell, (MappedStorage<'static>, Error)> {
        self.create_initialized(issuer, material, Some(image), mode)
    }

    fn create_initialized(
        &'static self,
        issuer: Handle,
        material: MappedStorage<'static>,
        image: Option<&[u8]>,
        mode: TurnMode,
    ) -> Result<PrivateCell, (MappedStorage<'static>, Error)> {
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        if let Err(error) = issuer.plan_initial_access(&mut plan) {
            return Err((material, error.into()));
        }
        self.plan(&mut plan);
        let mut material = Some(match image {
            Some(image) => InitializedCell::image(material, image)?,
            None => InitializedCell::cleared(material),
        });
        let result = plan.acquire(mode, |held| {
            material
                .as_ref()
                .expect("unpublished allocation")
                .check_spending(issuer, held)?;
            let publication = self.preflight_general(held)?;
            let input = material.take().expect("preflighted allocation");
            let rights = input.rights();
            let (cell, permit) = input.install(self, held, publication, None, rights);
            Ok(PrivateCell::new(cell, permit))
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

impl CellStorage {
    /// The recovering Flat owns the initial maintenance boundary. Preflight
    /// every physical and publication position before installing the closed
    /// instance, then publish its actual placed custody and prepaid return.
    pub(in crate::basis) fn publish_shared_candidate(
        &'static self,
        held: &mut TurnAccess<'_>,
        issuer: Handle,
        material: &mut Option<InitializedCell>,
        destination: Directory<'_>,
        object: &'static ObjectSlot<CellObject>,
        returning: &'static CellReturn,
        control: HoldingIdentity,
    ) -> Result<(Published<CellObject>, (Cell, CareId)), Error> {
        object.publish_with_receipt(destination, held, |held, _| {
            material
                .as_ref()
                .expect("unpublished candidate bytes")
                .check_spending(issuer, held)?;
            let publication = self.preflight_general(held)?;
            returning.check_empty(held)?;
            let maintenance = Care::initial(publication.id, control);
            let round = maintenance.id;
            let (mut cell, permit) = material
                .take()
                .expect("preflighted candidate bytes")
                .install(
                    self,
                    held,
                    publication,
                    Some(maintenance),
                    Rights::READ_WRITE,
                );
            cell.prepay_return(held, returning)
                .expect("preflighted original return");
            Ok((
                CellObject {
                    permit,
                    custody: Custody::Placed(returning),
                },
                (cell, round),
            ))
        })
    }
}

impl PrivateCell {
    pub fn id(&self) -> CellId {
        self.cell.id()
    }

    pub(in crate::basis) fn reference(&self) -> CellLocator {
        self.cell.reference()
    }

    /// Move the unique physical disposition into a private Slot.
    /// The uninstalled first-access ceiling is not a shared grant.
    pub(in crate::basis) fn into_disposition(self) -> Cell {
        assert!(self.cell.prepaid_return().is_none());
        self.cell
    }

    /// End this exact private or returned Cell's disposition, without
    /// installing a new physical access grant. The prepaid return receiver
    /// retains the original Cell until all uses and the refund settle.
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

    fn new(cell: Cell, permit: CellPermit) -> Self {
        Self { cell, permit }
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
                let PrivateCell { cell, permit } =
                    original.take().expect("private Cell disposition");
                Ok::<_, Error>(CellObject {
                    permit,
                    custody: Custody::Local(cell),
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
/// value from its Cage to the successor preserves the original return duty.
/// The unique physical disposition is local or has been committed to a Flat.
#[must_use]
pub struct CellObject {
    permit: CellPermit,
    custody: Custody,
}

enum Custody {
    Local(Cell),
    Placed(&'static CellReturn),
}

/// Exact original sharing cycle, not management authority or retained storage.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CellPublicationId(RootRef);

impl CellObject {
    pub fn id(&self) -> CellId {
        self.permit.cell.id()
    }

    fn local(&self) -> Result<&Cell, Error> {
        match &self.custody {
            Custody::Local(cell) => Ok(cell),
            Custody::Placed(_) => Err(Error::Access),
        }
    }

    /// The original exit of a placed Cell. The successor retains this object
    /// while the actual disposition is in the Flat or its return receiver.
    /// The receiver does not grant permission to consume any other Cell.
    pub fn placed_return(&self) -> Result<&'static CellReturn, Error> {
        match &self.custody {
            Custody::Placed(returning) => Ok(*returning),
            Custody::Local(_) => Err(Error::Scope),
        }
    }

    /// Recover private disposition only if the actual Cell remains local.
    /// An outstanding placement cannot cancel its funded return.
    pub fn into_private(mut self, mode: TurnMode) -> Result<PrivateCell, (Self, Error)> {
        let Custody::Local(cell) = &mut self.custody else {
            return Err((self, Error::Access));
        };
        let returning = cell.returning.expect("prepaid Cell return");
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        returning.plan(&mut plan);
        let result = plan.acquire(mode, |held| cell.cancel_return(held));
        match result
            .map_err(Error::from)
            .and_then(core::convert::identity)
        {
            Ok(()) => {
                let Custody::Local(cell) = self.custody else {
                    unreachable!("original local disposition")
                };
                Ok(PrivateCell {
                    cell,
                    permit: self.permit,
                })
            }
            Err(error) => Err((self, error)),
        }
    }

    /// Release a local disposition into its funded receiver. A placed
    /// disposition must instead be withdrawn by its actual Flat owner.
    pub fn release(self, mode: TurnMode) -> Result<(), (Self, Error)> {
        let Ok(cell) = self.local() else {
            return Err((self, Error::Access));
        };
        let reference = cell.reference();
        let returning = cell.returning.expect("prepaid Cell return");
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
                .local()?
                .shut_disposition(held)?;
            let original = original.take().expect("preflighted Cell object");
            let Custody::Local(cell) = original.custody else {
                unreachable!("original local disposition")
            };
            returning.receive_reserved(held, cell);
            Ok(())
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("untransferred Cell object"), error))
    }
}

impl Published<CellObject> {
    pub fn publication_id(&self) -> CellPublicationId {
        CellPublicationId(self.origin())
    }

    /// Discovery only: the final protected operation revalidates the original
    /// custody, physical admission, prepaid exit and root distribution gate.
    pub(in crate::basis) fn discover_disposition(
        &self,
        id: CellId,
        mode: TurnMode,
    ) -> Result<(CellLocator, &'static CellReturn), Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        self.plan_custody(&mut plan);
        plan.acquire(mode, |held| {
            let cell = self.resident(held)?.local()?;
            if cell.id() != id {
                return Err(Error::Scope);
            }
            Ok((
                cell.reference(),
                cell.returning.expect("prepaid Cell return"),
            ))
        })?
    }

    pub(in crate::basis) fn plan_disposition(&self, plan: &mut TurnPlan<'_, '_>) {
        self.plan_custody(plan);
        self.origin().plan(plan);
    }

    /// The target has already preflighted its exact Slot and result.
    /// This commit leaves the original exit in the Cage object, with the
    /// unique disposition and its obligation moving to the target Flat.
    pub(in crate::basis) fn place(
        &self,
        held: &mut TurnAccess<'_>,
        reference: CellLocator,
        returning: &'static CellReturn,
    ) -> Result<Cell, Error> {
        let cell = self.resident(held)?.local()?;
        if cell.id() != reference.id()
            || !cell
                .returning
                .is_some_and(|slot| core::ptr::eq(slot, returning))
        {
            return Err(Error::Scope);
        }
        reference.check_open(held)?;
        returning.check_reserved(held, reference.id())?;
        self.origin().check_distribution(held)?;
        let cell = self
            .update_resident(held, |object| {
                let Custody::Local(cell) =
                    core::mem::replace(&mut object.custody, Custody::Placed(returning))
                else {
                    unreachable!("preflighted local disposition")
                };
                cell
            })
            .expect("protected original Cell custody");
        Ok(cell)
    }

    /// Issue into independent typed record supply and holding positions.
    pub fn issue_access(
        &self,
        supply: RootSupply<CellPermit>,
        range: ByteRange,
        request: UseRequest,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<CellPermit>, BranchRevoker), Error> {
        let cell = self.access_cell(mode)?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        self.plan_custody(&mut plan);
        self.origin().plan(&mut plan);
        cell.slot().plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            let permit = self.access_permit(held, cell, range, request)?;
            Ok(supply.issue(held, self.origin(), permit, IssueSeal(()), |_, _| {})?)
        })?
    }

    fn access_cell(&self, mode: TurnMode) -> Result<CellLocator, Error> {
        let mut discovery = TurnWorkspace::<1>::new();
        let mut plan = discovery.plan();
        self.plan_custody(&mut plan);
        plan.acquire(mode, |held| Ok(self.resident(held)?.permit.cell))?
    }

    fn access_permit(
        &self,
        held: &mut TurnAccess<'_>,
        cell: CellLocator,
        range: ByteRange,
        request: UseRequest,
    ) -> Result<CellPermit, Error> {
        let original = self.resident(held)?.permit;
        if original.cell.id() != cell.id()
            || !original.range.covers(range)
            || !original.rights.covers(request.rights)
        {
            return Err(Error::Scope);
        }
        cell.check_issuance(held, request)?;
        Ok(CellPermit {
            cell,
            range,
            rights: request.rights,
            audience: request.audience,
        })
    }
}

/// A fully initialized private Cell awaiting actual retirement of its
/// construction access. It has no public grant or retained CPU address.
#[must_use]
pub struct PreparedCell(PrivateCell);

impl PreparedCell {
    pub fn id(&self) -> CellId {
        self.0.id()
    }

    /// # Safety
    /// The original construction mapping and all writable aliases must be
    /// closed, including translation and visibility obligations for this
    /// exact allocation. Retain this owner while completion is uncertain.
    pub unsafe fn confirm_closed(self) -> PrivateCell {
        self.0
    }
}

impl CellStorage {
    /// Initialize from a short, exclusive CPU borrow. On failure the original
    /// Plot and borrow return together. On success only the private slot owns
    /// the Plot. The mapping owner retains its independent unmap obligation.
    pub fn prepare_private<'a>(
        &'static self,
        issuer: Handle,
        material: MappedStorage<'a>,
        image: Option<&[u8]>,
        mode: TurnMode,
    ) -> Result<PreparedCell, (MappedStorage<'a>, Error)> {
        self.prepare_from(Spending::Initial(issuer), material, image, mode)
    }

    pub(crate) fn prepare_allocated<'a>(
        &'static self,
        budget: &'static crate::utils::allocator::treaty::CellBudget,
        material: MappedStorage<'a>,
        mode: TurnMode,
    ) -> Result<PreparedCell, (MappedStorage<'a>, Error)> {
        self.prepare_from(Spending::Ordinary(budget.permit()), material, None, mode)
    }

    fn prepare_from<'a>(
        &'static self,
        issuer: Spending,
        mut material: MappedStorage<'a>,
        image: Option<&[u8]>,
        mode: TurnMode,
    ) -> Result<PreparedCell, (MappedStorage<'a>, Error)> {
        use crate::basis::cell::{GeneralMaterial, full_range};
        use crate::utils::allocator::treaty::{InitialAccess, RamPurpose};
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        let planned = match issuer {
            Spending::Initial(handle) => handle.plan_initial_access(&mut plan),
            Spending::Ordinary(permit) => permit.plan_allowance(&mut plan).map_err(Into::into),
        };
        if let Err(error) = planned {
            return Err((material, error.into()));
        }
        self.plan(&mut plan);
        let (access, rights) = if image.is_some() {
            (InitialAccess::ReadExecute, Rights::READ_EXECUTE)
        } else {
            (InitialAccess::ReadWrite, Rights::READ_WRITE)
        };
        let checked = match issuer {
            Spending::Initial(handle) => handle.check_material(&material, access),
            Spending::Ordinary(permit) => material
                .initial_access(permit)
                .and_then(|actual| {
                    if actual == access {
                        Ok(())
                    } else {
                        Err(crate::utils::allocator::treaty::Error::PermitLimit)
                    }
                })
                .map_err(Into::into),
        };
        if let Err(error) = checked {
            return Err((material, error.into()));
        }
        if let Some(image) = image {
            if material.initialize_image(image).is_err() {
                return Err((material, Error::Scope));
            }
        } else {
            material.clear();
        }
        let mut original = Some(material);
        let result = plan.acquire(mode, |held| {
            let material = original.as_ref().unwrap();
            let actual = match issuer {
                Spending::Initial(handle) => {
                    handle.initial_access(held, material, RamPurpose::Cell)?
                }
                Spending::Ordinary(permit) => {
                    permit
                        .check_allowance(held)
                        .map_err(crate::basis::pend::Error::from)?;
                    material
                        .initial_access(permit)
                        .map_err(crate::basis::pend::Error::from)?
                }
            };
            if actual != access {
                return Err(Error::Scope);
            }
            let publication = self.preflight_general(held)?;
            let (allocation, _mapping) = original.take().unwrap().into_parts();
            let cell = self.install_general(
                held,
                publication,
                allocation,
                GeneralMaterial::Unmapped,
                None,
            );
            let permit = CellPermit {
                cell: cell.reference(),
                range: full_range(cell.physical()),
                rights,
                audience: None,
            };
            Ok(PreparedCell(PrivateCell::new(cell, permit)))
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("uncommitted preparation"), error))
    }
}

enum Spending {
    Initial(Handle),
    Ordinary(crate::utils::allocator::treaty::AllocationPermit),
}
