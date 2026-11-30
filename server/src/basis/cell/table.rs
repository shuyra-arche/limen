//! Original Cell and Pend custody for the MMU's dedicated table-page material.

use core::mem::MaybeUninit;

use super::{Cell, CellAccess, CellId, CellPermit, CellSlot, CellTurn, Error, TableOwner};
use crate::{
    basis::pend::{self, LeafAuthorization, initial::Handle},
    metal::{
        memory::{
            allocator::treaty::{InitialAccess, MappedStorage, RamPurpose, Retired},
            mmu::{
                table::{self, TableId},
                treaty::{TableMaterial, TableMaterialInfo},
            },
        },
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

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

pub type TableStore = table::TableStore<CellPage>;
pub type TableBranch = table::TableBranch<CellPage>;
pub type TableError = table::TableError<MaterialError>;
#[cfg(limen_target)]
pub type LocalRoot<'control, 'scope> =
    crate::metal::memory::mmu::internal::LocalRoot<'control, 'scope, CellPage>;
#[cfg(limen_cooperative)]
pub(crate) type LocalTranslation = crate::metal::memory::mmu::internal::LocalTranslation<CellPage>;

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
unsafe impl TableMaterial for CellPage {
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

    #[cfg(limen_cooperative)]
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
pub fn publish(
    store: &'static TableStore,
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
        let InitialAccess::ReadWrite = issuer
            .initial_access(
                held,
                original.as_ref().expect("unpublished material"),
                RamPurpose::PageTable,
            )
            .map_err(|error| TableError::Material(error.into()))?;
        let id = store.check_publication(held)?;
        let (cell, permit) = slot
            .publish(held, owner(id), &mut original)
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
