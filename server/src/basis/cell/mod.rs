//! Physical ownership and exact access registration.
//! Ordinary RAM construction and dedicated Internal table pages share the
//! same physical instance identity and source ownership.

use core::{fmt, ptr};

use limen_treaty::model::{ByteOffset, ByteRange, PhysicalRange};

use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    memory::{
        access::treaty::ram::{MappedRange, RetainedRange},
        allocator::treaty::{Allocation, AllocationId, MappedStorage, Retired},
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend::{self, LeafAuthorization, initial::Handle};

pub mod table;
#[cfg(any(limen_cooperative, test))]
use crate::metal::identity::treaty::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellId {
    slot: usize,
    generation: Generation,
}

/// A byte interval in an exact Cell generation. This value identifies a
/// target; physical access still requires a live grant and an accepted use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellRegion {
    pub cell: CellId,
    pub bytes: ByteRange,
}

struct State {
    generation: Option<Generation>,
    cell: Option<Record>,
    accesses: AccessStore,
}

struct Record {
    allocation: Allocation,
    storage: Storage,
    role: Role,
    admission: Admission,
    #[cfg(any(limen_cooperative, test))]
    last_maintenance: Option<Generation>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Admission {
    Open,
    #[cfg(any(limen_cooperative, test))]
    Maintaining(maintenance::Maintenance),
    Shut,
}

/// Original custodian of a dedicated table page, scoped to one supply generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) struct TableOwner {
    pub(in crate::basis) scope: usize,
    pub(in crate::basis) generation: Generation,
}

/// The dedicated first-use policy is not a different physical source.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Ordinary,
    Table(TableOwner),
}

enum Storage {
    Exclusive(MappedRange<'static>),
    Retained(RetainedRange<'static>),
    #[cfg(any(limen_cooperative, test))]
    Maintaining(AccessId),
}

/// Identifies one registered use in an exact Cell instance, not a permit
/// or the identity of the owner that consumes the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessId(Key<CellId>);

/// Exact generational location of the original consumer's accepted effect.
#[cfg(any(limen_cooperative, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessConsumer(pub(in crate::basis) pend::UseTarget);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AccessPhase {
    Prepared,
    Accepted,
}

#[derive(Clone, Copy)]
enum AccessState {
    Prepared {
        receiver: &'static AccessPreparation,
        source: &'static CellOrigin,
    },
    #[cfg(any(limen_cooperative, test))]
    Accepted(AccessConsumer),
}

#[derive(Debug)]
struct AccessRecord<S = AccessState> {
    id: AccessId,
    range: ByteRange,
    rights: Rights,
    state: S,
}

impl fmt::Debug for AccessState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Prepared { receiver, source } => formatter
                .debug_tuple("Prepared")
                .field(&ptr::from_ref(receiver))
                .field(&ptr::from_ref(source))
                .finish(),
            #[cfg(any(limen_cooperative, test))]
            Self::Accepted(consumer) => formatter.debug_tuple("Accepted").field(&consumer).finish(),
        }
    }
}

impl<S> AccessRecord<S> {
    fn prepare(id: AccessId, range: ByteRange, rights: Rights, state: S) -> (Self, CellAccess) {
        (
            Self {
                id,
                range,
                rights,
                state,
            },
            CellAccess { id },
        )
    }

    fn check(&self, access: &CellAccess) -> Result<(), Error> {
        if access.id != self.id {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

#[cfg(any(limen_cooperative, test))]
impl AccessRecord {
    fn check_consumer(&self, access: &CellAccess, consumer: AccessConsumer) -> Result<(), Error> {
        self.check(access)?;
        match self.state {
            AccessState::Accepted(original) if original == consumer => Ok(()),
            AccessState::Accepted(_) => Err(Error::Scope),
            _ => Err(Error::Access),
        }
    }

    fn accept_ordinary(
        &mut self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: &CellOrigin,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
    ) -> Result<(), Error> {
        self.check_prepared_ordinary(access, receiver, source, range, rights)?;
        self.state = AccessState::Accepted(consumer);
        Ok(())
    }

    fn check_prepared_ordinary(
        &self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: &CellOrigin,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        self.check(access)?;
        let AccessState::Prepared {
            receiver: original_receiver,
            source: original_source,
        } = self.state
        else {
            return Err(Error::Access);
        };
        if !ptr::eq(receiver, original_receiver)
            || !ptr::eq(source, original_source)
            || self.range != range
            || self.rights != rights
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

/// Explicitly supplied ordinary Cell access metadata, not data-page storage.
/// It stays with the stable Cell position across instance reuse.
pub struct AccessStorage<const CAPACITY: usize> {
    entries: [Entry<AccessRecord>; CAPACITY],
}

impl<const CAPACITY: usize> AccessStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for AccessStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

enum AccessStore {
    Table(Option<AccessRecord<AccessPhase>>),
    Ordinary(OrdinaryAccesses),
}

struct OrdinaryAccesses {
    scope: usize,
    entries: GenerationTable<'static, usize, AccessRecord>,
    active: usize,
    #[cfg(limen_cooperative)]
    direct: bool,
    // The exclusive maintenance exception is prepaid independently of
    // ordinary access capacity, including a completely full ordinary store.
    #[cfg(any(limen_cooperative, test))]
    exception: Option<maintenance::access::Exception>,
    #[cfg(any(limen_cooperative, test))]
    exception_generation: Option<Generation>,
}

impl OrdinaryAccesses {
    fn new<const CAPACITY: usize>(
        storage: &'static mut AccessStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        #[cfg(any(limen_cooperative, test))]
        if Slot::new(CAPACITY).is_none() {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            scope,
            entries,
            active: 0,
            #[cfg(limen_cooperative)]
            direct: false,
            #[cfg(any(limen_cooperative, test))]
            exception: None,
            #[cfg(any(limen_cooperative, test))]
            exception_generation: None,
        })
    }

    fn prepare(
        &mut self,
        cell: CellId,
        range: ByteRange,
        rights: Rights,
        receiver: &'static AccessPreparation,
        source: &'static CellOrigin,
    ) -> Result<CellAccess, Error> {
        #[cfg(limen_cooperative)]
        if self.direct {
            return Err(Error::Occupied);
        }
        let reservation = self.entries.reserve().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        let key = reservation.key();
        let id = AccessId(Key::new(cell, key.slot(), key.generation()));
        let (record, access) = AccessRecord::prepare(
            id,
            range,
            rights,
            AccessState::Prepared { receiver, source },
        );
        self.entries
            .publish(reservation, record)
            .expect("original reserved access position");
        self.active += 1;
        Ok(access)
    }

    fn cancel(&mut self, access: &CellAccess, receiver: &AccessPreparation) -> Result<(), Error> {
        let id = access.id.0;
        let key = Key::new(self.scope, id.slot(), id.generation());
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        let original = match record.state {
            AccessState::Prepared { receiver, .. } => receiver,
            #[cfg(any(limen_cooperative, test))]
            AccessState::Accepted(_) => return Err(Error::Scope),
        };
        if !ptr::eq(original, receiver) {
            return Err(Error::Scope);
        }
        record.check(access)?;
        self.remove(key);
        Ok(())
    }

    #[cfg(limen_cooperative)]
    fn original(&mut self, id: AccessId) -> Result<&mut AccessRecord, Error> {
        let key = Key::new(self.scope, id.0.slot(), id.0.generation());
        self.entries
            .get_mut(key)
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    fn remove(&mut self, key: Key<usize>) {
        self.entries.detach(key).expect("validated access");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached access");
        self.entries
            .release(reclamation)
            .expect("settled access position");
        self.active -= 1;
        #[cfg(limen_cooperative)]
        if self.direct {
            assert_eq!(self.active, 0);
            self.direct = false;
        }
    }
}

impl AccessStore {
    fn is_empty(&self) -> bool {
        match self {
            Self::Table(record) => record.is_none(),
            Self::Ordinary(store) => {
                #[cfg(any(limen_cooperative, test))]
                if store.exception.is_some() {
                    return false;
                }
                store.active == 0
            }
        }
    }

    fn table(&self) -> Result<&Option<AccessRecord<AccessPhase>>, Error> {
        match self {
            Self::Table(record) => Ok(record),
            Self::Ordinary(_) => Err(Error::Scope),
        }
    }

    fn table_mut(&mut self) -> Result<&mut Option<AccessRecord<AccessPhase>>, Error> {
        match self {
            Self::Table(record) => Ok(record),
            Self::Ordinary(_) => Err(Error::Scope),
        }
    }

    fn ordinary(&mut self) -> Result<&mut OrdinaryAccesses, Error> {
        match self {
            Self::Ordinary(store) => Ok(store),
            Self::Table(_) => Err(Error::Scope),
        }
    }

    fn table_accepted(&self, access: &CellAccess) -> Result<&AccessRecord<AccessPhase>, Error> {
        let record = self.table()?.as_ref().ok_or(Error::Access)?;
        record.check(access)?;
        if record.state != AccessPhase::Accepted {
            return Err(Error::Access);
        }
        Ok(record)
    }
}

fn full_range(physical: PhysicalRange) -> ByteRange {
    ByteRange::new(ByteOffset::new(0), ByteOffset::new(physical.length().get()))
        .expect("nonempty physical range")
}

/// One stable physical instance position. Dedicated table access has one
/// inline record; ordinary Cell access capacity is supplied explicitly.
pub struct CellSlot(TurnLock<State>);

pub(crate) struct CellTurn<'held> {
    slot: &'held CellSlot,
    state: &'held mut State,
}

impl CellSlot {
    pub const fn for_table() -> Self {
        Self(TurnLock::new(State {
            generation: None,
            cell: None,
            accesses: AccessStore::Table(None),
        }))
    }

    pub fn for_ordinary<const CAPACITY: usize>(
        storage: &'static mut AccessStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        Ok(Self(TurnLock::new(State {
            generation: None,
            cell: None,
            accesses: AccessStore::Ordinary(OrdinaryAccesses::new(storage)?),
        })))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("Cell storage");
    }

    pub(crate) fn together<'held, Owner>(
        &'held self,
        held: &'held mut TurnAccess<'_>,
        owner: &'held TurnLock<Owner>,
    ) -> (&'held mut Owner, CellTurn<'held>) {
        let (owner, state) = held
            .access_pair(owner, &self.0)
            .expect("original owner and Cell");
        (owner, CellTurn { slot: self, state })
    }

    pub(in crate::basis) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        owner: TableOwner,
        material: &mut Option<MappedStorage<'static>>,
    ) -> Result<(Cell, CellPermit), Error> {
        let role = Role::Table(owner);
        let id = self.preflight_publication(held, role)?;
        Ok(self.publish_preflighted(
            held,
            id,
            role,
            Admission::Open,
            material.take().expect("original issued material"),
            Rights::READ_WRITE,
        ))
    }

    fn preflight_publication(
        &'static self,
        held: &mut TurnAccess<'_>,
        role: Role,
    ) -> Result<CellId, Error> {
        let scope = core::ptr::from_ref(self).addr();
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.cell.is_some() {
            return Err(Error::Occupied);
        }
        if !matches!(
            (&state.accesses, role),
            (AccessStore::Table(_), Role::Table(_)) | (AccessStore::Ordinary(_), Role::Ordinary)
        ) || !state.accesses.is_empty()
        {
            return Err(Error::Scope);
        }
        let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
        Ok(CellId {
            slot: scope,
            generation,
        })
    }

    fn publish_preflighted(
        &'static self,
        held: &mut TurnAccess<'_>,
        id: CellId,
        role: Role,
        admission: Admission,
        material: MappedStorage<'static>,
        rights: Rights,
    ) -> (Cell, CellPermit) {
        let state = held.access(&self.0).expect("preflighted Cell storage");
        assert!(state.cell.is_none() && state.accesses.is_empty());
        assert_eq!(Generation::next(state.generation), Some(id.generation));
        let allocation = material.id();
        let physical = material.physical();
        let (issued, mapping) = material.into_parts();
        state.cell = Some(Record {
            allocation: issued,
            storage: match role {
                Role::Ordinary => Storage::Retained(mapping.into_retained()),
                Role::Table(_) => Storage::Exclusive(mapping),
            },
            role,
            admission,
            #[cfg(any(limen_cooperative, test))]
            last_maintenance: matches!(admission, Admission::Maintaining(_))
                .then_some(Generation::FIRST),
        });
        state.generation = Some(id.generation);
        (
            Cell(CellRef {
                slot: self,
                id,
                allocation,
                physical,
            }),
            CellPermit {
                cell: id,
                role,
                range: full_range(physical),
                rights,
            },
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Occupied,
    Capacity,
    Exhausted,
    Scope,
    Access,
    Shut,
    Pend(pend::Error),
    Acquire(TurnAcquireError),
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

/// Stable identity and geometry, not the physical disposition right.
#[derive(Clone, Copy)]
pub(in crate::basis) struct CellRef {
    slot: &'static CellSlot,
    id: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
}

/// The sole disposition right for the original physical instance.
#[must_use]
pub(crate) struct Cell(CellRef);

/// The first Read/Write ceiling covers this exact instance and range.
/// Its role restricts dedicated table access to the original table node.
#[derive(Clone, Copy)]
pub(crate) struct CellPermit {
    cell: CellId,
    role: Role,
    range: ByteRange,
    rights: Rights,
}

/// Linear evidence of the registered use, independent of its issuing permit.
#[must_use]
pub(crate) struct CellAccess {
    id: AccessId,
}

impl CellRef {
    pub(in crate::basis) fn slot(self) -> &'static CellSlot {
        self.slot
    }

    pub(in crate::basis) fn id(self) -> CellId {
        self.id
    }

    fn allocation(self) -> AllocationId {
        self.allocation
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn physical(self) -> PhysicalRange {
        self.physical
    }

    fn state<'held>(self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        let state = &mut *held.state;
        if !ptr::eq(self.slot, held.slot)
            || state.generation != Some(self.id.generation)
            || state.cell.is_none()
        {
            return Err(Error::Scope);
        }
        Ok(state)
    }
}

impl Cell {
    pub(crate) fn slot(&self) -> &'static CellSlot {
        self.0.slot
    }

    pub(crate) fn id(&self) -> CellId {
        self.0.id
    }

    pub(crate) fn allocation(&self) -> AllocationId {
        self.0.allocation
    }

    pub(crate) fn physical(&self) -> PhysicalRange {
        self.0.physical
    }

    fn state<'held>(&self, held: &'held mut CellTurn<'_>) -> Result<&'held mut State, Error> {
        self.0.state(held)
    }
}

/// A delegatable ceiling on one original ordinary Cell. A recipient can prepare
/// the exact selection or narrow it again. The original construction and Cell
/// still join every preparation and acceptance, including after a slot is reused.
#[cfg(limen_cooperative)]
#[derive(Clone, Copy)]
pub struct PhysicalGrant {
    source: &'static CellOrigin,
    cell: CellId,
    range: ByteRange,
    request: AccessRequest,
}

#[cfg(limen_cooperative)]
impl PhysicalGrant {
    pub fn narrow(self, range: ByteRange, request: AccessRequest) -> Result<Self, Error> {
        if !self.range.covers(range) {
            return Err(Error::Scope);
        }
        Ok(Self {
            range,
            request: self.request.narrow(request)?,
            ..self
        })
    }

    pub fn prepare(
        self,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        self.source
            .prepare(self.cell, self.range, self.request, receiver, mode)
    }
}

#[cfg(limen_cooperative)]
impl CellOrigin {
    pub fn grant(
        &'static self,
        id: CellId,
        range: ByteRange,
        request: AccessRequest,
        mode: TurnMode,
    ) -> Result<PhysicalGrant, Error> {
        let cell = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original Cell holding");
        cell.slot().plan(&mut plan);
        plan.acquire(mode, |held| {
            let (source, mut locked) = cell.slot().together(held, &self.0);
            let original = Self::original(source, id)?;
            let permit = original.holding.resolve()?;
            if permit.cell != id
                || permit.role != Role::Ordinary
                || !permit.range.covers(range)
                || !permit.rights.covers(request.rights)
            {
                return Err(Error::Scope);
            }
            if cell
                .state(&mut locked)?
                .cell
                .as_ref()
                .ok_or(Error::Scope)?
                .admission
                != Admission::Open
            {
                return Err(Error::Shut);
            }
            Ok(PhysicalGrant {
                source: self,
                cell: id,
                range,
                request,
            })
        })?
    }
}

mod closing;
pub(super) mod construction;
#[cfg(any(limen_cooperative, test))]
pub(super) mod conversion;
mod disposition;
#[cfg(any(limen_cooperative, test))]
pub(super) mod maintenance;
pub use closing::{AccessCursor, AccessDiscovery};
#[cfg(any(limen_cooperative, test))]
#[cfg(any(limen_cooperative, test))]
pub use disposition::CellReturn;
#[cfg(any(limen_cooperative, test))]
pub(in crate::basis) use maintenance::{ControlRef, MaintenanceExit};
#[cfg(any(limen_cooperative, test))]
pub use maintenance::{MaintenanceId, MaintenanceMode, MaintenancePhase};

mod access;
#[cfg(limen_cooperative)]
pub(in crate::basis) use access::Audience;
use access::Preparation;
pub use access::{AccessPreparation, AccessRequest, Rights};
mod origin;
pub use origin::CellOrigin;
use origin::Construction;
#[cfg(limen_cooperative)]
pub mod direct;
#[cfg(limen_cooperative)]
pub mod dma;
#[cfg(limen_cooperative)]
pub mod fixed_dma;
#[cfg(limen_cooperative)]
pub(super) use access::{AcceptedAccess, PreparedAccess};

#[cfg(test)]
#[path = "../../../tests/basis/cell.rs"]
mod tests;
