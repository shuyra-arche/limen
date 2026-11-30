//! Sparse logical holdings of unique physical dispositions.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{PageCount, PageOffset, PageRange, PageSize, PhysicalRange};

use super::{
    cell::{self, Cell, CellId},
    pend::{self, BranchRevoker, DirectSlot, HoldingAccess, HoldingLocator},
};
use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    index::{Insertion, Link, Tree},
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

mod content;
mod conversion;
mod holding;
mod holding_request;
mod maintenance;
#[cfg(limen_cooperative)]
pub(crate) use maintenance::PAIR_MAINTENANCE_TURNS;
mod retirement;

use content::Disposition;
pub use content::{
    ContentAction, ContentBoundary, ContentConfirmation, ContentConfirmationReceipt,
    ContentDecision, ContentDecisionId, ContentDisposition, ContentError, ContentEvidence,
    ContentEvidenceConsent, ContentEvidenceIssue, ContentEvidenceIssuer, ContentEvidenceOffer,
    ContentEvidencePermit, ContentEvidenceReceiver, ContentEvidenceRole, ContentPublication,
    ContentSpec, ContentState, ContentStorage, RECOVERY_ROLE_COUNT, RecoverableConstruction,
    RecoveryConsent, RecoveryHolding, RecoveryIssue, RecoveryIssuer, RecoveryOffer, RecoveryPermit,
    RecoveryReceiver, RecoveryReference, RecoveryRole,
};
pub use conversion::{ConversionReceipt, ConversionSource, FlatConversion};
pub use holding_request::{
    HoldingOperation, HoldingReceipt, HoldingRequest, HoldingRequestId, HoldingResult,
};
#[cfg(limen_cooperative)]
pub(crate) use maintenance::maintenance_successor;
#[cfg(test)]
pub(crate) use maintenance::while_copy_executing;
pub use maintenance::{
    MaintenanceAccess, MaintenanceControl, MaintenanceCopy, MaintenanceOutcome, MaintenanceReceipt,
    MaintenanceReceiver, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
    MaintenanceResult, MaintenanceSlice, cancel_maintenance_offer,
};
pub use retirement::{
    DeleteReceipt, FlatDelete, FlatRetirement, FlatReturn, RecoveryDeleteReceiver,
    RetirementMaintenance,
};

/// Exact logical space identity at one generation of its resident slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlatId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingId(Key<FlatId>, Generation);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldAt {
    pub flat: FlatId,
    pub start: PageOffset,
    pub holding: HoldingId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingInfo {
    pub held: HeldAt,
    pub range: PageRange,
    pub cell: CellId,
    pub physical: PhysicalRange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlatRight {
    Maintain,
    Release,
    Delete,
    Select,
    Hold,
    Transfer,
    Split,
    Merge,
}

/// One root's immutable authority on this Flat and window. A byte grant
/// or a retained reference to the same Flat does not confer this right.
#[derive(Clone, Copy)]
pub struct FlatPermit {
    flat: FlatId,
    range: PageRange,
    right: FlatRight,
}

/// The original Flat constructor's authority to publish independent roots
/// to supplied receiving positions. Ordinary Flat references cannot issue.
pub struct FlatIssuer {
    flat: FlatId,
    pages: PageCount,
}

impl FlatIssuer {
    pub fn issue(
        &self,
        flat: &Flat,
        receiver: &'static DirectSlot<FlatPermit>,
        range: PageRange,
        right: FlatRight,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, BranchRevoker), Error> {
        if self.flat != flat.id
            || range.end().get() > self.pages.get()
            || right == FlatRight::Delete
        {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&flat.slot.state).expect("original Flat issuer");
        #[cfg(limen_cooperative)]
        receiver.plan_publication(&mut plan);
        #[cfg(not(limen_cooperative))]
        receiver.plan(&mut plan);
        let permit = FlatPermit {
            flat: self.flat,
            range,
            right,
        };
        plan.acquire(mode, |held| {
            let state = flat.locked(held)?;
            state.check_open()?;
            state.check_ordinary()?;
            Ok(receiver.publish(held, permit)?)
        })?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cell(cell::Error),
    Content(ContentError),
    Pend(pend::Error),
    Source(crate::metal::memory::allocator::treaty::Error),
    Capacity,
    Exhausted,
    Conflict,
    Scope,
    Gone,
    Shut,
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<cell::Error> for Error {
    fn from(error: cell::Error) -> Self {
        Self::Cell(error)
    }
}

impl From<ContentError> for Error {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<crate::metal::memory::allocator::treaty::Error> for Error {
    fn from(error: crate::metal::memory::allocator::treaty::Error) -> Self {
        Self::Source(error)
    }
}

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}

#[derive(Clone, Copy)]
struct MaintenanceBinding {
    request: MaintenanceRequestId,
    receiver: Option<MaintenanceReceiver>,
}

struct Holding {
    serial: Generation,
    range: PageRange,
    cell: Cell,
    maintenance: Option<MaintenanceBinding>,
    content: Option<content::ContentHolding>,
}

impl FlatPermit {
    fn verify(self, at: HeldAt, range: PageRange, right: FlatRight) -> Result<(), Error> {
        self.verify_range(at.flat, range, right)
    }

    fn verify_range(self, flat: FlatId, range: PageRange, right: FlatRight) -> Result<(), Error> {
        if self.flat != flat || self.right != right || !self.range.covers(range) {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

pub struct HoldingStorage<const CAPACITY: usize> {
    entries: [Entry<Holding>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> HoldingStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for HoldingStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Open,
    Shutting,
    Retired,
}

struct State {
    id: FlatId,
    published: bool,
    phase: Phase,
    last_holding: Option<Generation>,
    next_retirement: PageOffset,
    disposition: Disposition,
    entries: GenerationTable<'static, FlatId, Holding>,
    tree: Tree,
}

/// Prepaid resident instance and sparse Holding storage. Only a fully
/// retired generation releases the slot for another publication.
pub struct FlatSlot {
    identity: usize,
    state: TurnLock<State>,
}

/// A trusted kernel binding to one exact Ordinary Flat generation. It
/// contains no borrow of mutable instance or Holding storage.
pub struct Flat {
    id: FlatId,
    pages: PageCount,
    granule: PageSize,
    slot: &'static FlatSlot,
}

impl State {
    fn check_ordinary(&self) -> Result<(), Error> {
        if !matches!(self.disposition, Disposition::Ordinary) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn check_instance(&self, id: FlatId) -> Result<(), Error> {
        if !self.published || self.id != id {
            return Err(Error::Gone);
        }
        Ok(())
    }

    fn check_open(&self) -> Result<(), Error> {
        if self.phase != Phase::Open {
            return Err(Error::Shut);
        }
        Ok(())
    }

    fn original(&self, expected: HeldAt) -> Result<&Holding, Error> {
        if expected.flat != self.id || expected.flat != expected.holding.0.scope() {
            return Err(Error::Scope);
        }
        self.entries
            .get(expected.holding.0)
            .filter(|holding| {
                holding.range.start() == expected.start && holding.serial == expected.holding.1
            })
            .ok_or(Error::Gone)
    }

    fn original_mut(&mut self, expected: HeldAt) -> Result<&mut Holding, Error> {
        self.original(expected)?;
        self.entries.get_mut(expected.holding.0).ok_or(Error::Gone)
    }

    fn held_at(&self, key: Key<FlatId>, holding: &Holding) -> HeldAt {
        HeldAt {
            flat: self.id,
            start: holding.range.start(),
            holding: HoldingId(key, holding.serial),
        }
    }

    fn prepare(&self, range: PageRange) -> Result<Insertion, Error> {
        self.check_ordinary()?;
        self.prepare_interval(range)
    }

    fn prepare_interval(&self, range: PageRange) -> Result<Insertion, Error> {
        self.check_open()?;
        Generation::next(self.last_holding).ok_or(Error::Exhausted)?;
        let position = self
            .tree
            .prepare(|slot| {
                let existing = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Holding")
                    .1
                    .range;
                if range.end() <= existing.start() {
                    Ordering::Less
                } else if range.start() >= existing.end() {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .map_err(|_| Error::Conflict)?;
        self.entries.check_reserve(1).map_err(reserve_error)?;
        Ok(position)
    }

    fn publish(&mut self, position: Insertion, range: PageRange, cell: Cell) -> HeldAt {
        let serial = Generation::next(self.last_holding).expect("preflighted Holding identity");
        let reservation = self.entries.reserve().expect("preflighted Holding slot");
        let key = reservation.key();
        let holding = Holding {
            serial,
            range,
            cell,
            maintenance: None,
            content: None,
        };
        let at = self.held_at(key, &holding);
        assert!(self.entries.publish(reservation, holding).is_ok());
        self.tree.insert(key.slot(), position);
        self.last_holding = Some(serial);
        at
    }

    fn remove(&mut self, expected: HeldAt) -> Cell {
        assert!(
            self.original(expected)
                .expect("original Holding")
                .maintenance
                .is_none(),
            "settle original maintenance before removing its Holding",
        );
        let key = expected.holding.0;
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original Holding");
        let (reclamation, holding) = self.entries.reclaim(key).expect("detached Holding");
        self.entries.release(reclamation).expect("settled Holding");
        holding.cell
    }
}

impl FlatSlot {
    pub fn new<const CAPACITY: usize>(
        storage: &'static mut HoldingStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let identity = ptr::from_ref(storage).addr();
        let id = FlatId {
            slot: identity,
            generation: Generation::FIRST,
        };
        let entries =
            GenerationTable::new(id, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            identity,
            state: TurnLock::new(State {
                id,
                published: false,
                phase: Phase::Retired,
                last_holding: None,
                next_retirement: PageOffset::new(0),
                disposition: Disposition::Ordinary,
                entries,
                tree: Tree::new(&mut storage.links),
            }),
        })
    }

    /// Publish the new instance and its original independent full-range
    /// DELETE owner in the same commit.
    pub fn publish(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, FlatDelete), Error> {
        let full = PageRange::new(PageOffset::new(0), PageOffset::new(pages.get()))
            .ok_or(Error::Capacity)?;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Flat slot");
        retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            retirement.preflight_publication(held)?;
            let state = held.access(&self.state).expect("original Flat slot");
            let id = self.next_identity(state)?;
            self.install(state, id, Disposition::Ordinary);
            let flat = Flat {
                id,
                pages,
                granule,
                slot: self,
            };
            let delete = retirement.publish(held, &flat, full);
            Ok((flat, FlatIssuer { flat: id, pages }, delete))
        })?
    }

    fn next_identity(&self, state: &State) -> Result<FlatId, Error> {
        if state.phase != Phase::Retired {
            return Err(Error::Conflict);
        }
        if !state.published {
            return Ok(state.id);
        }
        let generation = Generation::next(Some(state.id.generation)).ok_or(Error::Exhausted)?;
        Ok(FlatId {
            slot: self.identity,
            generation,
        })
    }

    fn install(&self, state: &mut State, id: FlatId, disposition: Disposition) {
        assert!(state.tree.is_empty());
        if state.published {
            state
                .entries
                .recycle_empty(id)
                .expect("fully retired Holding storage");
        }
        state.id = id;
        state.published = true;
        state.phase = Phase::Open;
        state.last_holding = None;
        state.next_retirement = PageOffset::new(0);
        state.disposition = disposition;
    }
}

impl Flat {
    fn locked<'a>(&self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held.access(&self.slot.state).expect("original Flat slot");
        state.check_instance(self.id)?;
        Ok(state)
    }

    pub fn id(&self) -> FlatId {
        self.id
    }

    pub fn phase(&self) -> Result<Phase, Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.phase)
        })?
    }
}
