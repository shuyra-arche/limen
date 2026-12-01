//! Physical ownership and exact access registration.
//! Ordinary RAM construction and dedicated Internal table pages share the
//! same physical instance identity and source ownership.

use core::{fmt, mem::MaybeUninit, ptr};

use limen_treaty::model::{ByteOffset, ByteRange, PhysicalRange};

use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError, Slot},
    memory::{
        access::treaty::ram::{MappedRange, RetainedRange},
        allocator::treaty::{Allocation, AllocationId, MappedStorage, Retired},
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::pend::{self, LeafAuthorization, initial::Handle};

pub mod table;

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

/// Physical byte access rights; the original issuer chooses the ceiling at Cell publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights(u8);

impl Rights {
    pub const READ: Self = Self(1);
    pub const WRITE: Self = Self(2);
    pub const EXECUTE: Self = Self(4);
    pub const READ_WRITE: Self = Self(3);
    pub const READ_EXECUTE: Self = Self(5);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(in crate::basis) fn covers(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) enum Audience {
    Direct(usize),
    DirectDma(usize),
    Cpu(crate::basis::nest::identity::ContextId),
    Units(
        crate::basis::nest::identity::ContextId,
        &'static [crate::basis::unit::UnitId],
    ),
    Requester(
        crate::basis::nest::identity::ContextId,
        crate::basis::nest::identity::RequesterSlotId,
    ),
    Reserved(crate::basis::nest::identity::RequesterReservation),
    Closed(
        crate::basis::nest::identity::ContextId,
        &'static [crate::basis::nest::identity::RequesterReservation],
    ),
    Qualified(crate::basis::nest::identity::ContextId),
}

#[cfg(limen_cooperative)]
impl Audience {
    fn covers(self, child: Self) -> bool {
        use Audience::*;
        match (self, child) {
            (Cpu(parent), Units(context, _)) => parent == context,
            (Units(parent, allowed), Units(context, selected)) => {
                parent == context && selected.iter().all(|id| allowed.contains(id))
            }
            (Qualified(parent), Qualified(id) | Requester(id, _) | Closed(id, _)) => parent == id,
            (Qualified(parent), Reserved(id)) => parent == id.context,
            (Requester(parent, source), Reserved(id)) => {
                parent == id.context && source == id.source
            }
            (Closed(parent, members), Reserved(id)) => {
                parent == id.context && members.contains(&id)
            }
            (Closed(parent, allowed), Closed(id, selected)) => {
                parent == id && selected.iter().all(|member| allowed.contains(member))
            }
            (Requester(parent, source), Closed(id, selected)) => {
                parent == id && selected.iter().all(|member| member.source == source)
            }
            _ => self == child,
        }
    }
}

/// Scope selected by the original physical access issuer. An explicit
/// projection request permits the eligible members of one exact Context
/// to use these bytes under the supplied rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessRequest {
    rights: Rights,
    #[cfg(limen_cooperative)]
    audience: Option<Audience>,
}

impl From<Rights> for AccessRequest {
    /// A byte access without any projection audience.
    fn from(rights: Rights) -> Self {
        Self {
            rights,
            #[cfg(limen_cooperative)]
            audience: None,
        }
    }
}

#[cfg(limen_cooperative)]
impl AccessRequest {
    /// Authorize the one separately qualified isolation group in this exact
    /// device Context. The resulting access cannot be consumed by a CPU.
    pub fn for_requester(
        context: crate::basis::nest::identity::ContextId,
        source: crate::basis::nest::identity::RequesterSlotId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::Requester(context, source)),
        }
    }

    /// Permit future sources only after the device owner qualifies their entire
    /// isolation group for the original Context's supported singleton profile.
    pub fn for_qualified_requesters(
        context: crate::basis::nest::identity::ContextId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::Qualified(context)),
        }
    }

    /// Authorize exactly these Unit generations, including an empty population.
    pub fn for_units(
        context: crate::basis::nest::identity::ContextId,
        members: &'static [crate::basis::unit::UnitId],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.len() > Self::MAX_RESERVATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::Units(context, members)),
        })
    }

    pub const MAX_RESERVATIONS: usize = 8;

    /// The immutable caller-paid list names exact, previously reserved associations.
    pub fn for_reservations(
        context: crate::basis::nest::identity::ContextId,
        members: &'static [crate::basis::nest::identity::RequesterReservation],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.is_empty()
            || members.len() > Self::MAX_RESERVATIONS
            || members.iter().any(|m| m.context != context)
        {
            return Err(Error::Scope);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::Closed(context, members)),
        })
    }

    pub fn narrow(self, child: Self) -> Result<Self, Error> {
        if self.rights.covers(child.rights)
            && match (self.audience, child.audience) {
                (Some(parent), Some(child)) => parent.covers(child),
                (None, None) => true,
                _ => false,
            }
        {
            Ok(child)
        } else {
            Err(Error::Scope)
        }
    }

    pub fn for_context(context: crate::basis::nest::identity::ContextId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::Cpu(context)),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AccessPhase {
    Prepared,
    Accepted,
}

#[derive(Clone, Copy)]
enum AccessState {
    Table {
        owner: TableOwner,
        phase: AccessPhase,
    },
    Prepared {
        receiver: &'static AccessPreparation,
        source: &'static CellConstruction,
    },
    #[cfg(any(limen_cooperative, test))]
    Accepted(AccessConsumer),
    #[cfg(any(limen_cooperative, test))]
    Maintenance {
        round: MaintenanceId,
        phase: AccessPhase,
        source: &'static CellConstruction,
    },
}

#[derive(Debug)]
struct AccessRecord {
    id: AccessId,
    range: ByteRange,
    rights: Rights,
    state: AccessState,
}

impl fmt::Debug for AccessState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Table { owner, phase } => formatter
                .debug_tuple("Table")
                .field(&owner)
                .field(&phase)
                .finish(),
            Self::Prepared { receiver, source } => formatter
                .debug_tuple("Prepared")
                .field(&ptr::from_ref(receiver))
                .field(&ptr::from_ref(source))
                .finish(),
            #[cfg(any(limen_cooperative, test))]
            Self::Accepted(consumer) => formatter.debug_tuple("Accepted").field(&consumer).finish(),
            #[cfg(any(limen_cooperative, test))]
            Self::Maintenance {
                round,
                phase,
                source,
            } => formatter
                .debug_tuple("Maintenance")
                .field(&round)
                .field(&phase)
                .field(&ptr::from_ref(source))
                .finish(),
        }
    }
}

impl AccessRecord {
    fn prepare(
        id: AccessId,
        range: ByteRange,
        rights: Rights,
        state: AccessState,
    ) -> (Self, CellAccess) {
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
        source: &CellConstruction,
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
        source: &CellConstruction,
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
    Table(Option<AccessRecord>),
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
        source: &'static CellConstruction,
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
        let AccessState::Prepared {
            receiver: original, ..
        } = record.state
        else {
            return Err(Error::Scope);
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

    fn table(&self) -> Result<&Option<AccessRecord>, Error> {
        match self {
            Self::Table(record) => Ok(record),
            Self::Ordinary(_) => Err(Error::Scope),
        }
    }

    fn table_mut(&mut self) -> Result<&mut Option<AccessRecord>, Error> {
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

    fn table_accepted(&self, access: &CellAccess) -> Result<&AccessRecord, Error> {
        let record = self.table()?.as_ref().ok_or(Error::Access)?;
        record.check(access)?;
        if !matches!(
            record.state,
            AccessState::Table {
                phase: AccessPhase::Accepted,
                ..
            }
        ) {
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
    pub const fn new() -> Self {
        Self(TurnLock::new(State {
            generation: None,
            cell: None,
            accesses: AccessStore::Table(None),
        }))
    }

    pub fn for_cells<const CAPACITY: usize>(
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

impl Default for CellSlot {
    fn default() -> Self {
        Self::new()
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

    fn table_permit<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
        permit: CellPermit,
    ) -> Result<(&'held mut Option<AccessRecord>, TableOwner), Error> {
        let state = self.state(held)?;
        let record = state.cell.as_ref().expect("live Cell");
        if record.admission != Admission::Open {
            return Err(Error::Shut);
        }
        let Role::Table(table) = record.role else {
            return Err(Error::Scope);
        };
        if permit.cell != self.0.id
            || permit.role != record.role
            || permit.range != full_range(self.0.physical)
            || permit.rights != Rights::READ_WRITE
        {
            return Err(Error::Scope);
        }
        Ok((state.accesses.table_mut()?, table))
    }

    pub(crate) fn prepare(
        &self,
        held: &mut CellTurn<'_>,
        permit: CellPermit,
    ) -> Result<CellAccess, Error> {
        let (record, table) = self.table_permit(held, permit)?;
        if record.is_some() {
            return Err(Error::Access);
        }
        // The dedicated table slot is never recycled within this Cell.
        let id = AccessId(Key::new(
            self.0.id,
            Slot::new(0).expect("dedicated access slot"),
            Generation::FIRST,
        ));
        let (entry, access) = AccessRecord::prepare(
            id,
            permit.range,
            permit.rights,
            AccessState::Table {
                owner: table,
                phase: AccessPhase::Prepared,
            },
        );
        *record = Some(entry);
        Ok(access)
    }

    pub(crate) fn accept(
        &self,
        held: &mut CellTurn<'_>,
        permit: CellPermit,
        access: &CellAccess,
    ) -> Result<(), Error> {
        let (record, table) = self.table_permit(held, permit)?;
        let record = record.as_mut().ok_or(Error::Access)?;
        record.check(access)?;
        let AccessState::Table { owner, phase } = &mut record.state else {
            return Err(Error::Scope);
        };
        if *owner != table {
            return Err(Error::Scope);
        }
        if *phase != AccessPhase::Prepared {
            return Err(Error::Access);
        }
        if record.range != permit.range || record.rights != permit.rights {
            return Err(Error::Scope);
        }
        *phase = AccessPhase::Accepted;
        Ok(())
    }

    pub(crate) fn bytes<'held>(
        &self,
        held: &'held mut CellTurn<'_>,
        access: &CellAccess,
    ) -> Result<&'held mut [MaybeUninit<u8>], Error> {
        let state = self.state(held)?;
        let range = state.accesses.table_accepted(access)?.range;
        let record = state.cell.as_mut().expect("live Cell");
        let Storage::Exclusive(mapping) = &mut record.storage else {
            return Err(Error::Access);
        };
        let start = usize::try_from(range.start().get()).map_err(|_| Error::Scope)?;
        let end = usize::try_from(range.end().get()).map_err(|_| Error::Scope)?;
        mapping.bytes().get_mut(start..end).ok_or(Error::Scope)
    }

    /// Locate the bytes of this exact accepted, retained table use. The
    /// caller keeps both owners protected during any native access.
    #[cfg(limen_cooperative)]
    pub(crate) fn retained_table(
        &self,
        held: &mut CellTurn<'_>,
        access: &CellAccess,
    ) -> Result<core::ptr::NonNull<[MaybeUninit<u8>]>, Error> {
        let state = self.state(held)?;
        let registered = state.accesses.table_accepted(access)?;
        if registered.range != full_range(self.0.physical)
            || registered.rights != Rights::READ_WRITE
        {
            return Err(Error::Scope);
        }
        let record = state.cell.as_ref().expect("live Cell");
        let Storage::Retained(storage) = &record.storage else {
            return Err(Error::Access);
        };
        Ok(storage.bytes())
    }

    /// Retain the exact storage while ending its exclusive byte reference.
    pub(crate) fn freeze(&self, held: &mut CellTurn<'_>, access: &CellAccess) -> Result<(), Error> {
        let state = self.state(held)?;
        state.accesses.table_accepted(access)?;
        let record = state.cell.as_ref().expect("live Cell");
        if !matches!(record.storage, Storage::Exclusive(_)) {
            return Err(Error::Access);
        }
        let record = held.state.cell.take().expect("checked Cell access");
        let Storage::Exclusive(mapping) = record.storage else {
            unreachable!("checked exclusive mapping");
        };
        held.state.cell = Some(Record {
            storage: Storage::Retained(mapping.into_retained()),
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
        let state = self.state(held)?;
        state.accesses.table_accepted(access)?;
        let record = state.cell.as_ref().expect("live Cell");
        if !matches!(record.storage, Storage::Retained(_)) {
            return Err(Error::Access);
        }
        let record = held.state.cell.take().expect("checked Cell access");
        let Storage::Retained(mapping) = record.storage else {
            unreachable!("checked retained mapping");
        };
        held.state.cell = Some(Record {
            storage: Storage::Exclusive(unsafe { mapping.into_exclusive() }),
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
        let state = self.state(held)?;
        let record = state.cell.as_ref().expect("live Cell");
        let registered = state.accesses.table()?;
        if record.role != Role::Table(owner) || registered.is_some() != access.is_some() {
            return Err(Error::Scope);
        }
        if let Some(access) = access {
            registered.as_ref().expect("registered use").check(access)?;
        }
        if !matches!(record.storage, Storage::Exclusive(_)) {
            return Err(Error::Access);
        }
        let Record {
            allocation,
            storage,
            ..
        } = state.cell.take().expect("validated Cell");
        let Storage::Exclusive(_ended) = storage else {
            unreachable!("checked exclusive mapping");
        };
        // Hardware reachability has ended and the former mapping is no longer used.
        *state.accesses.table_mut().expect("validated table storage") = None;
        Ok(unsafe { allocation.retire() })
    }
}

struct Construction {
    cell: CellRef,
    disposition: Option<Cell>,
    holding: LeafAuthorization<CellPermit>,
}

/// Permanent receiving position for an ordinary RAM construction and its
/// first direct Pend holding. The disposition can leave for a real Flat
/// without moving or revoking that independent holding.
pub struct CellConstruction(TurnLock<Option<Construction>>);

/// A delegatable ceiling on one original ordinary Cell. A recipient can prepare
/// the exact selection or narrow it again. The original construction and Cell
/// still join every preparation and acceptance, including after a slot is reused.
#[cfg(limen_cooperative)]
#[derive(Clone, Copy)]
pub struct PhysicalGrant {
    source: &'static CellConstruction,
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
impl CellConstruction {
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

impl CellConstruction {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    /// Recover the original publication by its exact Allocation identity.
    pub fn locate(&self, allocation: AllocationId) -> Result<Option<CellId>, Error> {
        Ok(self.0.acquire(|state| {
            state.as_ref().and_then(|record| {
                (record.cell.allocation() == allocation).then_some(record.cell.id())
            })
        })?)
    }

    fn original(state: &mut Option<Construction>, id: CellId) -> Result<&mut Construction, Error> {
        state
            .as_mut()
            .filter(|record| record.cell.id() == id)
            .ok_or(Error::Scope)
    }

    /// Observe the direct holding's current ceiling, not access authority
    /// that can be reused after dropping this protection.
    pub fn initial_range(&self, id: CellId) -> Result<ByteRange, Error> {
        self.0.acquire(|state| {
            let record = Self::original(state, id)?;
            let permit = record.holding.resolve()?;
            Ok(permit.range)
        })?
    }

    /// The trusted construction receiver closes its own first branch,
    /// independently of the original Allocation spending branch.
    pub fn revoke(&self, id: CellId) -> Result<(), Error> {
        self.0.acquire(|state| {
            Self::original(state, id)?.holding.shut();
            Ok(())
        })?
    }

    /// Settle the direct operation holding without releasing disposition.
    pub fn release(&self, id: CellId) -> Result<(), Error> {
        self.0.acquire(|state| {
            Self::original(state, id)?.holding.consume()?;
            Ok(())
        })?
    }

    /// Register one physical byte access in the original supplied receiver.
    /// No hardware or ordinary byte access is authorized by preparation.
    pub fn prepare(
        &'static self,
        id: CellId,
        range: ByteRange,
        request: impl Into<AccessRequest>,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let request = request.into();
        let expected = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell))??;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        self.plan_access_preparation(&mut plan, expected, receiver);
        plan.acquire(mode, |held| {
            self.prepare_locked(held, expected, range, request, receiver)
        })?
    }

    pub(in crate::basis) fn plan_access_preparation<'a>(
        &'a self,
        plan: &mut TurnPlan<'a, '_>,
        expected: CellRef,
        receiver: &'static AccessPreparation,
    ) {
        plan.insert(&self.0).expect("original construction");
        expected.slot().plan(plan);
        plan.insert(&receiver.0).expect("original access receiver");
    }

    /// Prepare access to the already selected Cell in the same Turn as its
    /// caller's checks, using only the original live physical authorization.
    pub(in crate::basis) fn prepare_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        expected: CellRef,
        range: ByteRange,
        request: AccessRequest,
        receiver: &'static AccessPreparation,
    ) -> Result<AccessId, Error> {
        let rights = request.rights;
        if held.access(&receiver.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let slot = expected.slot();
        let id = expected.id();
        let (construction, state) = held.access_pair(&self.0, &slot.0).ok_or(Error::Scope)?;
        let original = Self::original(construction, id)?;
        let permit = original.holding.resolve()?;
        if permit.cell != id
            || permit.role != Role::Ordinary
            || !permit.range.covers(range)
            || !permit.rights.covers(rights)
        {
            return Err(Error::Scope);
        }
        let mut locked = CellTurn { slot, state };
        let state = expected.state(&mut locked)?;
        let record = state.cell.as_ref().expect("live Cell");
        if record.admission != Admission::Open {
            return Err(Error::Shut);
        }
        if record.role != Role::Ordinary || !matches!(record.storage, Storage::Retained(_)) {
            return Err(Error::Access);
        }
        let access = state
            .accesses
            .ordinary()?
            .prepare(id, range, rights, receiver, self)?;
        let id = access.id;
        *held.access(&receiver.0).expect("original access receiver") = Some(Preparation {
            slot,
            #[cfg(limen_cooperative)]
            source: self,
            #[cfg(limen_cooperative)]
            audience: request.audience,
            access,
        });
        Ok(id)
    }

    /// Permanently close physical admission independently of the first
    /// authorization branch. Existing preparations and accepted uses retain
    /// their original settlement paths.
    pub fn shut(&self, id: CellId, mode: TurnMode) -> Result<(), Error> {
        let slot = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell.slot()))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original construction");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (construction, mut locked) = slot.together(held, &self.0);
            let original = Self::original(construction, id)?;
            if original.disposition.is_none() {
                return Err(Error::Access);
            }
            let record = original
                .cell
                .state(&mut locked)?
                .cell
                .as_mut()
                .expect("live Cell");
            record.admission = Admission::Shut;
            Ok(())
        })?
    }

    /// Return the original Cell only after all access registrations settle.
    /// The real receiver takes the exact original Allocation retirement;
    /// refund remains an independent Allocator operation.
    ///
    /// # Safety
    /// The receiver belongs to the actual durable return owner. Preserve
    /// the backing storage and original mapping until this transfer.
    pub unsafe fn retire(
        &self,
        id: CellId,
        receiver: &mut Option<Retired>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if receiver.is_some() {
            return Err(Error::Occupied);
        }
        let slot = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell.slot()))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original construction");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (construction, mut cell_locked) = slot.together(held, &self.0);
            let original = Self::original(construction, id)?;
            let cell = original.disposition.as_ref().ok_or(Error::Access)?;
            let retired = unsafe { cell.retire_ordinary(&mut cell_locked) }?;
            // Every admitted preparation must be settled before transferring
            // the original disposition to the return owner.
            original.holding.shut();
            match original.holding.consume() {
                Ok(_) | Err(pend::Error::Exhausted) => {}
                Err(_) => unreachable!("direct holding consumption"),
            }
            *receiver = Some(retired);
            *construction = None;
            Ok(())
        })?
    }
}

impl Default for CellConstruction {
    fn default() -> Self {
        Self::new()
    }
}

struct Preparation {
    #[cfg(limen_cooperative)]
    audience: Option<Audience>,
    slot: &'static CellSlot,
    // The direct root belongs to this exact construction and Cell generation.
    // No additional authority or independent holding is created by preparation.
    #[cfg(limen_cooperative)]
    source: &'static CellConstruction,
    access: CellAccess,
}

/// Actual durable receiving position for one ordinary prepared access. The
/// original Cell and this receiver jointly publish and cancel its linear
/// credential. An AccessId returned to an observer is not that credential.
pub struct AccessPreparation(TurnLock<Option<Preparation>>);

impl AccessPreparation {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn observe(&self) -> Result<Option<AccessId>, Error> {
        Ok(self
            .0
            .acquire(|state| state.as_ref().map(|p| p.access.id))?)
    }

    /// Cancel only the exact unaccepted preparation. Revocation and release
    /// of its source holding cannot invalidate this settlement path.
    pub fn cancel(&self, id: AccessId, mode: TurnMode) -> Result<(), Error> {
        let slot = self.0.acquire(|state| {
            state
                .as_ref()
                .filter(|p| p.access.id == id)
                .map(|p| p.slot)
                .ok_or(Error::Scope)
        })??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original access receiver");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (preparation, locked) = slot.together(held, &self.0);
            let original = preparation
                .as_ref()
                .filter(|p| p.access.id == id)
                .ok_or(Error::Scope)?;
            let cell = id.0.scope();
            let state = locked.state;
            if !core::ptr::eq(slot, original.slot)
                || cell.slot != core::ptr::from_ref(slot).addr()
                || state.generation != Some(cell.generation)
                || state.cell.is_none()
            {
                return Err(Error::Scope);
            }
            state.accesses.ordinary()?.cancel(&original.access, self)?;
            *preparation = None;
            Ok(())
        })?
    }
}

impl Default for AccessPreparation {
    fn default() -> Self {
        Self::new()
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

#[cfg(limen_cooperative)]
mod access;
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
