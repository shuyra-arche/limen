//! Original Cell and Pend custody for the MMU's dedicated table-page material.

use core::mem::MaybeUninit;

use super::{
    AccessId, AccessPhase, AccessRecord, Allocation, Cell, CellAccess, CellId, CellPermit, CellRef,
    CellSlot, CellTurn, Error, MappedRange, RetainedRange, Rights, Role, SlotBody, full_range,
};
use crate::metal::identity::treaty::{Generation, Key, Slot};
use crate::{
    basis::pend::{self, LeafAuthorization, initial::Handle},
    metal::{
        memory::{
            allocator::treaty::{InitialAccess, MappedStorage, RamPurpose, Retired},
            mmu::{
                table::{self, TableId},
                treaty::{TableFormat, TableMaterial as MmuTableMaterial, TableMaterialInfo},
            },
        },
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

pub(super) struct TableSlot {
    pub(super) record: Option<TableRecord>,
    pub(super) access: Option<AccessRecord<AccessPhase>>,
}

pub(super) struct TableRecord {
    pub(super) allocation: Allocation,
    pub(super) storage: TableMaterial,
    pub(super) owner: TableOwner,
}

/// Original custodian of a dedicated table page, scoped to one supply generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) struct TableOwner {
    pub(in crate::basis) scope: usize,
    pub(in crate::basis) generation: Generation,
}

pub(super) enum TableMaterial {
    Exclusive(MappedRange<'static>),
    Retained(RetainedRange<'static>),
}

impl CellSlot {
    pub(super) fn preflight_table(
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
    ) -> Result<(Cell, CellPermit), Error> {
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
        Ok((
            Cell(CellRef {
                slot: self,
                id,
                allocation,
                physical,
            }),
            CellPermit {
                cell: id,
                role: Role::Table(owner),
                range: full_range(physical),
                rights: Rights::READ_WRITE,
            },
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaterialError {
    Cell(Error),
    Pend(pend::Error),
}

impl From<Error> for MaterialError {
    fn from(error: Error) -> Self {
        Self::Cell(error)
    }
}

impl From<pend::Error> for MaterialError {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

/// Cell material held by the actual Metal Table node.
pub struct CellPage {
    cell: Cell,
    access: CellAccess,
}

pub struct PreparedPage {
    cell: Cell,
    holding: LeafAuthorization<CellPermit>,
    access: Option<CellAccess>,
}

pub struct PageTurn<'held>(CellTurn<'held>);

pub type TableError = table::TableError<MaterialError>;

fn owner(node: TableId) -> TableOwner {
    TableOwner {
        scope: node.scope(),
        generation: node.generation(),
    }
}

fn info(cell: &Cell) -> TableMaterialInfo<CellId, CellSlot> {
    TableMaterialInfo {
        slot: cell.slot(),
        identity: cell.id(),
        allocation: cell.allocation(),
        physical: cell.physical(),
    }
}

// Acceptance consumes the only original HeldPend in the same Turn as the
// dedicated access. The stored Cell and access remain the single linear pair.
unsafe impl MmuTableMaterial for CellPage {
    type Id = CellId;
    type Slot = CellSlot;
    type Error = MaterialError;
    type Prepared = PreparedPage;
    type Turn<'held> = PageTurn<'held>;

    fn info(&self) -> TableMaterialInfo<CellId, CellSlot> {
        info(&self.cell)
    }

    fn prepared_info(prepared: &PreparedPage) -> TableMaterialInfo<CellId, CellSlot> {
        info(&prepared.cell)
    }

    fn plan<'a>(slot: &'a CellSlot, plan: &mut TurnPlan<'a, '_>) {
        slot.plan(plan);
    }

    fn together<'held, Owner>(
        slot: &'held CellSlot,
        held: &'held mut TurnAccess<'_>,
        owner: &'held TurnLock<Owner>,
    ) -> (&'held mut Owner, PageTurn<'held>) {
        let (owner, cell) = slot.together(held, owner);
        (owner, PageTurn(cell))
    }

    fn prepare(prepared: &mut PreparedPage, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        let permit = prepared.holding.resolve()?;
        if prepared.access.is_none() {
            prepared.access = Some(prepared.cell.prepare(&mut held.0, permit)?);
        }
        Ok(())
    }

    fn accept(
        mut prepared: PreparedPage,
        held: &mut PageTurn<'_>,
    ) -> Result<Self, (PreparedPage, TableError)> {
        let checked = (|| {
            let permit = prepared
                .holding
                .resolve()
                .map_err(MaterialError::from)
                .map_err(TableError::Material)?;
            let access = prepared.access.as_ref().ok_or(TableError::State)?;
            prepared
                .cell
                .accept(&mut held.0, permit, access)
                .map_err(MaterialError::from)
                .map_err(TableError::Material)?;
            Ok(())
        })();
        if let Err(error) = checked {
            return Err((prepared, error));
        }
        prepared
            .holding
            .consume()
            .expect("validated original holding");
        Ok(Self {
            cell: prepared.cell,
            access: prepared.access.expect("accepted original access"),
        })
    }

    fn shut(prepared: &mut PreparedPage) {
        prepared.holding.shut();
    }

    fn bytes<'held>(
        &self,
        held: &'held mut PageTurn<'_>,
    ) -> Result<&'held mut [MaybeUninit<u8>], MaterialError> {
        Ok(self.cell.bytes(&mut held.0, &self.access)?)
    }

    fn freeze(&self, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        Ok(self.cell.freeze(&mut held.0, &self.access)?)
    }

    unsafe fn thaw(&self, held: &mut PageTurn<'_>) -> Result<(), MaterialError> {
        Ok(unsafe { self.cell.thaw(&mut held.0, &self.access) }?)
    }

    unsafe fn live(
        &self,
        held: &mut PageTurn<'_>,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, MaterialError> {
        Ok(self.cell.retained_table(&mut held.0, &self.access)?)
    }

    unsafe fn retire(
        &self,
        held: &mut PageTurn<'_>,
        node: TableId,
    ) -> Result<Retired, MaterialError> {
        Ok(self
            .cell
            .retire_private(&mut held.0, owner(node), Some(&self.access))?)
    }

    fn abort(
        prepared: &PreparedPage,
        held: &mut PageTurn<'_>,
        node: TableId,
    ) -> Result<Retired, MaterialError> {
        Ok(prepared
            .cell
            .retire_private(&mut held.0, owner(node), prepared.access.as_ref())?)
    }
}

/// Publish the exact dedicated Cell, its first Pend and its private Table node.
/// A rejected publication returns the original unconsumed storage.
pub fn publish<F: TableFormat>(
    store: &'static table::TableStore<CellPage, F>,
    slot: &'static CellSlot,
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
        let (cell, permit) = slot
            .publish_table(held, owner(id), &mut original)
            .map_err(|error| TableError::Material(error.into()))?;
        store.publish_preparation(
            held,
            id,
            PreparedPage {
                cell,
                holding: LeafAuthorization::held(permit),
                access: None,
            },
        );
        Ok(id)
    });
    committed
        .map_err(TableError::from)
        .and_then(core::convert::identity)
        .map_err(|error| {
            (
                original.expect("failed publication preserves material"),
                error,
            )
        })
}

impl TableSlot {
    fn accepted(&self, access: &CellAccess) -> Result<&AccessRecord<AccessPhase>, Error> {
        let record = self.access.as_ref().ok_or(Error::Access)?;
        record.check(access)?;
        if record.state != AccessPhase::Accepted {
            return Err(Error::Access);
        }
        Ok(record)
    }
}

impl Cell {
    fn table_permit<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
        permit: CellPermit,
    ) -> Result<&'held mut Option<AccessRecord<AccessPhase>>, Error> {
        let slot = self.state(held)?.table_mut()?;
        let record = slot.record.as_ref().expect("live table Cell");
        if permit.cell != self.0.id
            || permit.role != Role::Table(record.owner)
            || permit.range != full_range(self.0.physical)
            || permit.rights != Rights::READ_WRITE
        {
            return Err(Error::Scope);
        }
        Ok(&mut slot.access)
    }

    pub(crate) fn prepare(
        &self,
        held: &mut CellTurn<'_>,
        permit: CellPermit,
    ) -> Result<CellAccess, Error> {
        let record = self.table_permit(held, permit)?;
        if record.is_some() {
            return Err(Error::Access);
        }
        // The dedicated table slot is never recycled within this Cell.
        let id = AccessId(Key::new(
            self.0.id,
            Slot::new(0).expect("dedicated access slot"),
            Generation::FIRST,
        ));
        let (entry, access) =
            AccessRecord::prepare(id, permit.range, permit.rights, AccessPhase::Prepared);
        *record = Some(entry);
        Ok(access)
    }

    pub(crate) fn accept(
        &self,
        held: &mut CellTurn<'_>,
        permit: CellPermit,
        access: &CellAccess,
    ) -> Result<(), Error> {
        let record = self.table_permit(held, permit)?;
        let record = record.as_mut().ok_or(Error::Access)?;
        record.check(access)?;
        if record.state != AccessPhase::Prepared {
            return Err(Error::Access);
        }
        if record.range != permit.range || record.rights != permit.rights {
            return Err(Error::Scope);
        }
        record.state = AccessPhase::Accepted;
        Ok(())
    }

    pub(crate) fn bytes<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
        access: &CellAccess,
    ) -> Result<&'held mut [MaybeUninit<u8>], Error> {
        let slot = self.state(held)?.table_mut()?;
        let range = slot.accepted(access)?.range;
        let record = slot.record.as_mut().expect("live table Cell");
        let TableMaterial::Exclusive(mapping) = &mut record.storage else {
            return Err(Error::Access);
        };
        let start = usize::try_from(range.start().get()).map_err(|_| Error::Scope)?;
        let end = usize::try_from(range.end().get()).map_err(|_| Error::Scope)?;
        mapping.bytes().get_mut(start..end).ok_or(Error::Scope)
    }

    /// Locate the bytes of this exact accepted, retained table use. The
    /// caller keeps both owners protected during any native access.
    pub(crate) fn retained_table(
        &self,
        held: &mut CellTurn<'_>,
        access: &CellAccess,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, Error> {
        let slot = self.state(held)?.table_mut()?;
        let registered = slot.accepted(access)?;
        if registered.range != full_range(self.0.physical)
            || registered.rights != Rights::READ_WRITE
        {
            return Err(Error::Scope);
        }
        let record = slot.record.as_ref().expect("live table Cell");
        let TableMaterial::Retained(storage) = &record.storage else {
            return Err(Error::Access);
        };
        Ok(storage.bytes())
    }

    /// Retain the exact storage while ending its exclusive byte reference.
    pub(crate) fn freeze(&self, held: &mut CellTurn<'_>, access: &CellAccess) -> Result<(), Error> {
        let slot = self.state(held)?.table_mut()?;
        slot.accepted(access)?;
        let record = slot.record.as_ref().expect("live table Cell");
        if !matches!(record.storage, TableMaterial::Exclusive(_)) {
            return Err(Error::Access);
        }
        let record = slot.record.take().expect("checked Cell access");
        let TableMaterial::Exclusive(mapping) = record.storage else {
            unreachable!("checked exclusive mapping");
        };
        slot.record = Some(TableRecord {
            storage: TableMaterial::Retained(mapping.into_retained()),
            ..record
        });
        Ok(())
    }

    /// # Safety
    /// The original owner has excluded all hardware and conflicting access to
    /// this page and kept its original working mapping live.
    pub(crate) unsafe fn thaw(
        &self,
        held: &mut CellTurn<'_>,
        access: &CellAccess,
    ) -> Result<(), Error> {
        let slot = self.state(held)?.table_mut()?;
        slot.accepted(access)?;
        let record = slot.record.as_ref().expect("live table Cell");
        if !matches!(record.storage, TableMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let record = slot.record.take().expect("checked Cell access");
        let TableMaterial::Retained(mapping) = record.storage else {
            unreachable!("checked retained mapping");
        };
        slot.record = Some(TableRecord {
            storage: TableMaterial::Exclusive(unsafe { mapping.into_exclusive() }),
            ..record
        });
        Ok(())
    }

    /// Withdraw the original table's only private use and end its mapped borrow.
    ///
    /// The actual table owner has excluded publication to hardware and retains
    /// the TableStore Turn. Prepared and accepted private uses both end here.
    pub(in crate::basis) fn retire_private(
        &self,
        held: &mut CellTurn<'_>,
        owner: TableOwner,
        access: Option<&CellAccess>,
    ) -> Result<Retired, Error> {
        let slot = self.state(held)?.table_mut()?;
        let record = slot.record.as_ref().expect("live table Cell");
        let registered = &slot.access;
        if record.owner != owner || registered.is_some() != access.is_some() {
            return Err(Error::Scope);
        }
        if let Some(access) = access {
            registered.as_ref().expect("registered use").check(access)?;
        }
        if !matches!(record.storage, TableMaterial::Exclusive(_)) {
            return Err(Error::Access);
        }
        let TableRecord {
            allocation,
            storage,
            ..
        } = slot.record.take().expect("validated Cell");
        let TableMaterial::Exclusive(_ended) = storage else {
            unreachable!("checked exclusive mapping");
        };
        // Hardware reachability has ended and the former mapping is no longer used.
        slot.access = None;
        Ok(unsafe { allocation.retire() })
    }
}
