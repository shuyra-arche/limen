//! Ordinary sparse logical holdings of the unique physical disposition.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{ByteRange, PageCount, PageOffset, PageRange, PageSize, PhysicalRange};

use super::{
    authority::HoldingSource,
    cell::{
        self, AccessCursor, AccessId, AccessPreparation, Cell, CellConstruction, CellId, CellRef,
        CellReturn, MaintenanceAccess, MaintenanceControl, MaintenanceCopy, MaintenanceId,
        MaintenanceMode, MaintenancePhase, MaintenanceReceiver, MaintenanceRequest,
        MaintenanceRequestId, MaintenanceSlice, ObservedSlice, Rights,
    },
    pend::{self, RootHolding, RootRef, RootRevoker, RootSlot},
};
use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    index::{Insertion, Link, Tree},
    memory::access::treaty::ram::synchronize_coherent,
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

mod content;
mod content_operations;
mod conversion;
mod holding_request;
#[cfg(limen_cooperative)]
mod maintenance_cage;
mod recoverable;
mod recovery_cells;
mod recovery_maintenance;
mod retirement;

pub use content::{
    ContentAction, ContentBoundary, ContentDecision, ContentDecisionId, ContentDisposition,
    ContentError, ContentEvidence, ContentEvidenceConsent, ContentEvidenceIssue,
    ContentEvidenceIssuer, ContentEvidenceOffer, ContentEvidencePermit, ContentEvidenceReceiver,
    ContentEvidenceRole, ContentPublication, ContentSpec, ContentState, ContentStorage,
};
pub use content_operations::{ContentConfirmation, ContentConfirmationReceipt};
pub use conversion::{ConversionReceipt, FlatConversion};
pub use holding_request::{
    HoldingOperation, HoldingReceipt, HoldingRequest, HoldingRequestId, HoldingResult,
};
use recoverable::Disposition;
pub use recoverable::{
    RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoveryConsent, RecoveryHolding, RecoveryIssue,
    RecoveryIssuer, RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryRole,
};
pub use recovery_cells::RecoveryReference;
pub use retirement::{
    DeleteReceipt, FlatDelete, FlatRetirement, FlatReturn, RecoveryDeleteReceiver,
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
        receiver: &'static RootSlot<FlatPermit>,
        range: PageRange,
        right: FlatRight,
        mode: TurnMode,
    ) -> Result<(RootHolding<FlatPermit>, RootRevoker), Error> {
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

struct Holding {
    serial: Generation,
    range: PageRange,
    cell: Cell,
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

fn holding_request(
    ticket: HoldingRequestId,
    input: HoldingOperation,
    attempt: impl FnOnce() -> Result<HoldingResult, Error>,
) -> Result<HoldingResult, Error> {
    if let Some(result) = ticket.replay(input)? {
        return Ok(result);
    }
    match attempt() {
        Ok(result) => Ok(result),
        // Another invocation can have completed the original request
        // between observation and discovery of its now-removed input.
        Err(error) => ticket.replay(input).ok().flatten().ok_or(error),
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
            content: None,
        };
        let at = self.held_at(key, &holding);
        assert!(self.entries.publish(reservation, holding).is_ok());
        self.tree.insert(key.slot(), position);
        self.last_holding = Some(serial);
        at
    }

    fn remove(&mut self, expected: HeldAt) -> Cell {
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

    fn range(&self, at: PageOffset, cell: CellRef) -> Result<PageRange, Error> {
        let length = self.granule.covering(cell.physical().length());
        let range = at.range(length).ok_or(Error::Scope)?;
        if range.end().get() > self.pages.get() {
            return Err(Error::Scope);
        }
        Ok(range)
    }

    fn reference(&self, expected: HeldAt) -> Result<CellRef, Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.original(expected)?.cell.reference())
        })?
    }

    pub fn inspect(&self, at: PageOffset) -> Result<Option<HoldingInfo>, Error> {
        if at.get() >= self.pages.get() {
            return Err(Error::Scope);
        }
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            let Some(slot) = state.tree.find(|slot| {
                let range = state
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Holding")
                    .1
                    .range;
                if at < range.start() {
                    Ordering::Less
                } else if at >= range.end() {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            }) else {
                return Ok(None);
            };
            let (key, holding) = state
                .entries
                .published_at(slot.index())
                .expect("indexed Holding");
            Ok(Some(HoldingInfo {
                held: state.held_at(key, holding),
                range: holding.range,
                cell: holding.cell.id(),
                physical: holding.cell.physical(),
            }))
        })?
    }

    /// Receive the original construction's disposition under a live HOLD
    /// covering the full target interval. Replays read the original result.
    pub fn hold(
        &self,
        at: PageOffset,
        source: &'static CellConstruction,
        id: CellId,
        hold: RootHolding<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = HoldingOperation::Hold {
            target: self.id,
            at,
            hold: hold.reference(),
            construction: source,
            cell: id,
        };
        let result = holding_request(ticket, input, || {
            let cell = source.disposition(id)?;
            let range = self.range(at, cell)?;
            let mut workspace = TurnWorkspace::<5>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("target Flat");
            source.plan_disposition(&mut plan);
            cell.slot().plan(&mut plan);
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                hold.resolve(held)?
                    .verify_range(self.id, range, FlatRight::Hold)?;
                let position = self.locked(held)?.prepare(range)?;
                let disposition = source.take_disposition(held, cell)?;
                let state = self.locked(held).expect("validated target Flat");
                let result = HoldingResult::Held(state.publish(position, range, disposition));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let HoldingResult::Held(held) = result else {
            unreachable!("holding request retains its original operation")
        };
        Ok(held)
    }

    /// Verify full source TRANSFER and destination HOLD windows before
    /// jointly moving the original Cell and recording its new Holding.
    pub fn transfer(
        &self,
        expected: HeldAt,
        target: &Self,
        at: PageOffset,
        transfer: RootHolding<FlatPermit>,
        hold: RootHolding<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let input = HoldingOperation::Transfer {
            source: expected,
            transfer: transfer.reference(),
            target: target.id,
            at,
            hold: hold.reference(),
        };
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        let result = holding_request(ticket, input, || {
            if ptr::eq(self.slot, target.slot) {
                return Err(Error::Scope);
            }
            let cell = self.reference(expected)?;
            let range = target.range(at, cell)?;
            let mut workspace = TurnWorkspace::<6>::new();
            let mut plan = workspace.plan();
            plan.insert(&self.slot.state).expect("source Flat");
            plan.insert(&target.slot.state).expect("target Flat");
            cell.slot().plan(&mut plan);
            transfer.plan(&mut plan)?;
            hold.plan(&mut plan)?;
            ticket.plan(&mut plan);
            plan.acquire(mode, |held| {
                if let Some(result) = ticket.check(held, input)? {
                    return Ok(result);
                }
                self.check_right(
                    held,
                    expected,
                    transfer.reference(),
                    FlatRight::Transfer,
                    false,
                )?;
                hold.resolve(held)?
                    .verify_range(target.id, range, FlatRight::Hold)?;
                cell.check_open(held)?;
                let (source, destination) = held
                    .access_pair(&self.slot.state, &target.slot.state)
                    .expect("distinct Flat slots");
                destination.check_instance(target.id)?;
                if source.original(expected)?.cell.id() != cell.id() {
                    return Err(Error::Scope);
                }
                let position = destination.prepare(range)?;
                let original = source.remove(expected);
                let result =
                    HoldingResult::Transferred(destination.publish(position, range, original));
                ticket.finish(held, input, result);
                Ok(result)
            })?
        })?;
        let HoldingResult::Transferred(held) = result else {
            unreachable!("holding request retains its original operation")
        };
        Ok(held)
    }

    /// Match logical scope and exact HeldAt before preparing a byte access
    /// at the original Cell receiver. A later transfer cannot redirect it.
    pub fn select_access(
        &self,
        expected: HeldAt,
        select: RootHolding<FlatPermit>,
        authority: &'static CellConstruction,
        range: ByteRange,
        rights: Rights,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let cell = self.reference(expected)?;
        let logical_page = |offset: u64| {
            expected
                .start
                .get()
                .checked_add(offset)
                .map(PageOffset::new)
                .ok_or(Error::Scope)
        };
        let first = logical_page(range.start().get() / self.granule.get())?;
        let end = logical_page(1 + (range.end().get() - 1) / self.granule.get())?;
        let pages = PageRange::new(first, end).ok_or(Error::Scope)?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("source Flat");
        select.plan(&mut plan)?;
        authority.plan_access_preparation(&mut plan, cell, receiver);
        plan.acquire(mode, |held| {
            let state = self.locked(held)?;
            state.check_ordinary()?;
            let original = state.original(expected)?;
            if original.cell.id() != cell.id() || !original.range.covers(pages) {
                return Err(Error::Scope);
            }
            select
                .resolve(held)?
                .verify(expected, pages, FlatRight::Select)?;
            Ok(authority.prepare_locked(held, cell, range, rights, receiver)?)
        })?
    }

    /// Permanently shut the physical admission and move the exact Cell to
    /// its prepaid independent return position in the same joint commit.
    /// The logical interval can be reused immediately; physical RAM cannot.
    pub fn release(
        &self,
        expected: HeldAt,
        receiver: &'static CellReturn,
        release: RootHolding<FlatPermit>,
        ticket: HoldingRequestId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let input = HoldingOperation::Release {
            source: expected,
            release: release.reference(),
            receiver,
        };
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        holding_request(ticket, input, || {
            self.with_holding_plan::<5, _>(
                expected,
                mode,
                |plan| {
                    receiver.plan(plan);
                    release.plan(plan)?;
                    ticket.plan(plan);
                    Ok(())
                },
                |held, cell| {
                    if let Some(result) = ticket.check(held, input)? {
                        return Ok(result);
                    }
                    self.check_right(
                        held,
                        expected,
                        release.reference(),
                        FlatRight::Release,
                        false,
                    )?;
                    receiver.check_empty(held)?;
                    cell.check_open(held)?;
                    let state = self.locked(held).expect("validated source Flat");
                    let original = state.remove(expected);
                    original
                        .shut_disposition(held)
                        .expect("preflighted open Cell");
                    receiver.receive(held, original);
                    let result = HoldingResult::Released {
                        held: expected,
                        cell: cell.id(),
                    };
                    ticket.finish(held, input, result);
                    Ok(result)
                },
            )
        })?;
        Ok(())
    }

    // Keep the original Holding identity and the actual Cell protected
    // together for each bounded maintenance decision.
    fn with_holding<R>(
        &self,
        expected: HeldAt,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_holding_plan::<2, R>(expected, mode, |_| Ok(()), apply)
    }

    fn with_holding_plan<'a, const N: usize, R>(
        &'a self,
        expected: HeldAt,
        mode: TurnMode,
        extend: impl FnOnce(&mut TurnPlan<'a, '_>) -> Result<(), Error>,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let cell = self.reference(expected)?;
        let mut workspace = TurnWorkspace::<N>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        cell.slot().plan(&mut plan);
        extend(&mut plan)?;
        plan.acquire(mode, |held| {
            let state = self.locked(held)?;
            if state.original(expected)?.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            apply(held, cell)
        })?
    }

    fn check_right(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        root: RootRef<FlatPermit>,
        right: FlatRight,
        open: bool,
    ) -> Result<(), Error> {
        let state = self.locked(held)?;
        state.check_ordinary()?;
        if open {
            state.check_open()?;
        }
        let range = state.original(at)?.range;
        root.resolve(held)?.verify(at, range, right)
    }

    /// Prepay one exact request with a separate live successor root.
    /// The successor must accept this specific offer before freeze.
    pub fn prepare_maintenance<'a>(
        &self,
        expected: HeldAt,
        maintenance: MaintenanceMode,
        current: impl Into<HoldingSource<'a, FlatPermit>>,
        successor: RootRef<FlatPermit>,
        request: &'static MaintenanceRequest,
        mode: TurnMode,
    ) -> Result<MaintenanceRequestId, Error> {
        let current = current.into().discover()?;
        self.with_holding_plan::<8, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan)?;
                successor.plan(plan)?;
                request.plan(plan);
                Ok(())
            },
            |held, cell| {
                let current = current.holding(held)?;
                self.check_right(
                    held,
                    expected,
                    current.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
                self.check_right(held, expected, successor, FlatRight::Maintain, true)?;
                Ok(request.offer(held, expected, cell.id(), maintenance, current, successor)?)
            },
        )
    }

    pub fn accept_maintenance(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        successor: RootHolding<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<4, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                self.check_right(
                    held,
                    expected,
                    successor.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
                Ok(ticket.accept(held, expected, cell.id(), successor)?)
            },
        )
    }

    /// Freeze one complete Holding only with its original accepted request
    /// and both still-live roots. The Cell retains the drain independently.
    pub fn begin_maintenance<'a>(
        &self,
        expected: HeldAt,
        ticket: MaintenanceRequestId,
        current: impl Into<HoldingSource<'a, FlatPermit>>,
        mode: TurnMode,
    ) -> Result<MaintenanceId, Error> {
        let successor = ticket.successor()?;
        let current = current.into().discover()?;
        self.with_holding_plan::<8, _>(
            expected,
            mode,
            |plan| {
                current.plan(plan)?;
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let current = current.holding(held)?;
                self.check_right(
                    held,
                    expected,
                    current.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
                self.check_right(held, expected, successor, FlatRight::Maintain, true)?;
                Ok(cell.begin_maintenance(held, expected, ticket, current)?)
            },
        )
    }

    /// Consume the pre-accepted succession only when the original round
    /// has no work in its exclusive access phase.
    pub fn takeover_maintenance(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        ticket: MaintenanceRequestId,
        successor: RootHolding<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<4, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                self.check_right(
                    held,
                    expected,
                    successor.reference(),
                    FlatRight::Maintain,
                    false,
                )?;
                Ok(cell.takeover_maintenance(held, expected, id, ticket, successor)?)
            },
        )
    }

    pub fn maintenance_phase(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.maintenance_phase(held, expected, id)?)
        })
    }

    /// Reacquire the single original Draining cursor, including after
    /// the discovery worker was interrupted. No new access is issued.
    pub fn maintenance_accesses(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<AccessCursor, Error> {
        self.with_holding(expected, mode, |held, cell| {
            cell.maintenance_phase(held, expected, id)?;
            Ok(AccessCursor::maintaining(id, cell.slot(), held)?)
        })
    }

    /// Recover the original in-flight exception's resident receiver from the
    /// Cell. This allows an actual worker to settle it after either controller
    /// or the caller that initiated the access disappears.
    pub fn maintenance_receiver(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MaintenanceReceiver, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.maintenance_receiver(held, expected, id, access)?)
        })
    }

    /// Advance one original drain or visibility step. The actual empty
    /// AccessStore admits Synchronizing; a separate qualified coherent
    /// memory barrier outside Turns admits Quiescent for that same round.
    ///
    /// # Safety
    /// Only coherent Normal CPU RAM is admitted by this local profile.
    /// The original owner excludes all independent accesses (including
    /// remote processors, devices and noncoherent aliases) and keeps
    /// the backing mapping valid. All previously accepted accesses must
    /// complete their own actual retirement contracts. A fence is not
    /// a substitute for those contracts or any required cache maintenance.
    pub unsafe fn advance_maintenance(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        let (phase, synchronize) = self.with_holding(expected, mode, |held, cell| {
            let phase = cell.maintenance_phase(held, expected, id)?;
            if matches!(phase, MaintenancePhase::Draining { .. }) {
                return Ok((cell.advance_drain(held, expected, id)?, false));
            }
            Ok((
                phase,
                matches!(phase, MaintenancePhase::Synchronizing { .. }),
            ))
        })?;
        if !synchronize {
            return Ok(phase);
        }
        let MaintenancePhase::Synchronizing { after } = phase else {
            unreachable!("original visibility boundary");
        };
        synchronize_coherent();
        self.with_holding(expected, mode, |held, cell| {
            Ok(unsafe { cell.finish_synchronization(held, expected, id, after) }?)
        })
    }

    /// Bind an actual grouped holder to this Flat's retained founding issue.
    /// Preparing or accepting bytes still checks the exact round and window
    /// under the joint Turn. An observer cannot obtain this actuator.
    pub fn recovery_maintenance_control(
        &self,
        holder: RecoveryHolding,
        mode: TurnMode,
    ) -> Result<MaintenanceControl, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        holder.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let issue = self.recovery_issue_locked(held)?;
            let permit = holder.resolve(held, issue, self.id)?;
            if !matches!(
                permit.role(),
                RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain
            ) {
                return Err(Error::Scope);
            }
            Ok(MaintenanceControl::recovery(holder, issue))
        })?
    }

    fn check_maintenance_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        control: MaintenanceControl,
    ) -> Result<(), Error> {
        if let Some(ordinary) = control.ordinary_holding() {
            return self.check_right(
                held,
                expected,
                ordinary.reference(),
                FlatRight::Maintain,
                true,
            );
        }
        let (holding, issue) = control
            .recovery_holding()
            .expect("grouped maintenance role");
        self.check_recovery_maintenance_access_locked(held, expected, &holding, issue)
    }

    fn with_maintenance_authority<R>(
        &self,
        expected: HeldAt,
        control: MaintenanceControl,
        authority: &CellConstruction,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_holding_plan::<5, _>(
            expected,
            mode,
            |plan| {
                control.plan(plan)?;
                authority.plan_disposition(plan);
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| {
                self.check_maintenance_access_locked(held, expected, control)?;
                apply(held, cell)
            },
        )
    }

    /// Prepare one bounded zero operation under the real current direct
    /// byte grant. It consumes the old stable boundary and reserves the
    /// original exception slot, without exposing any storage.
    pub fn prepare_zero(
        &self,
        slice: MaintenanceSlice<impl Into<MaintenanceControl>>,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let (slice, control) = slice.observe_control();
        self.with_maintenance_authority(
            slice.held,
            control,
            slice.authority,
            receiver,
            mode,
            |held, cell| {
                let boundary = content::ContentBoundary {
                    held: slice.held,
                    maintenance: slice.round,
                    after: slice.after,
                };
                let cancellation = self.plan_content_access_locked(held, boundary)?;
                let access = cell.prepare_zero(held, slice, control, receiver)?;
                self.publish_content_access_locked(held, boundary, cancellation);
                Ok(access)
            },
        )
    }

    /// Accept the exact prepared zero only while the original direct
    /// byte grant is still live. The receiver retains the actual mapping.
    pub fn accept_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        control: impl Into<MaintenanceControl>,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let control = control.into();
        let original = receiver.slice(access)?;
        if original.held != expected
            || original.round != id
            || original.control != control.reference()
        {
            return Err(Error::Scope);
        }
        self.with_maintenance_authority(
            expected,
            control,
            original.authority,
            receiver,
            mode,
            |held, cell| Ok(cell.accept_zero(held, expected, id, access, control, receiver)?),
        )
    }

    pub fn cancel_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, true, mode)
    }

    /// Finish the original completed operation even when its grant or
    /// Flat ordinary admission has closed. The next synchronization
    /// must match this exact AccessId.
    pub fn finish_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, false, mode)
    }

    fn settle_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        cancel: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        if receiver.replay(expected, id, access, cancel)? {
            return Ok(());
        }
        self.with_holding_plan::<3, _>(
            expected,
            mode,
            |plan| {
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| Ok(cell.settle_zero(held, expected, id, access, receiver, cancel)?),
        )
    }

    /// Protect the two real Flat/Holding and Cell positions, and, when
    /// admitting a new effect, both independently held physical grants.
    /// A same-Flat operation uses the same actual Turn only once.
    fn with_copy<R>(
        &self,
        destination: &Self,
        slices: [ObservedSlice; 2],
        receiver: &'static MaintenanceCopy,
        controls: Option<[MaintenanceControl; 2]>,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, [CellRef; 2]) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let [read, write] = slices;
        let source = self.reference(read.held)?;
        let target = destination.reference(write.held)?;
        if source.id() == target.id() || source.physical().overlaps(target.physical()) {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<9>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("source Flat");
        plan.insert(&destination.slot.state)
            .expect("destination Flat");
        source.slot().plan(&mut plan);
        target.slot().plan(&mut plan);
        receiver.plan(&mut plan);
        if let Some([read_control, write_control]) = controls {
            read.authority.plan_disposition(&mut plan);
            write.authority.plan_disposition(&mut plan);
            read_control.plan(&mut plan)?;
            write_control.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            for (side, (flat, slice, original)) in
                [(self, read, source), (destination, write, target)]
                    .into_iter()
                    .enumerate()
            {
                let state = flat.locked(held)?;
                if state.original(slice.held)?.cell.id() != original.id() {
                    return Err(Error::Scope);
                }
                if let Some(controls) = controls {
                    flat.check_maintenance_access_locked(held, slice.held, controls[side])?;
                }
            }
            apply(held, [source, target])
        })?
    }

    /// Prepare one Read/Write copy between two exact, separately
    /// quiescent maintained Cells. Neither side is published on rejection.
    pub fn prepare_copy(
        &self,
        read: MaintenanceSlice<impl Into<MaintenanceControl>>,
        destination: &Self,
        write: MaintenanceSlice<impl Into<MaintenanceControl>>,
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<[AccessId; 2], Error> {
        let (read, read_control) = read.observe_control();
        let (write, write_control) = write.observe_control();
        let controls = [read_control, write_control];
        self.with_copy(
            destination,
            [read, write],
            receiver,
            Some(controls),
            mode,
            |held, cells| {
                let [read_boundary, write_boundary] =
                    [read, write].map(|slice| content::ContentBoundary {
                        held: slice.held,
                        maintenance: slice.round,
                        after: slice.after,
                    });
                let read_cancellation = self.plan_content_access_locked(held, read_boundary)?;
                let write_cancellation =
                    destination.plan_content_access_locked(held, write_boundary)?;
                let accesses = receiver.prepare(held, cells, [read, write], controls)?;
                self.publish_content_access_locked(held, read_boundary, read_cancellation);
                destination.publish_content_access_locked(held, write_boundary, write_cancellation);
                Ok(accesses)
            },
        )
    }

    /// Revalidate both actual direct grants and preparations before
    /// transferring either original working mapping into the receiver.
    pub fn accept_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        controls: [impl Into<MaintenanceControl>; 2],
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let controls = controls.map(Into::into);
        let slices = receiver.slices(accesses)?;
        if slices.map(|slice| slice.control) != controls.map(MaintenanceControl::reference) {
            return Err(Error::Scope);
        }
        self.with_copy(
            destination,
            slices,
            receiver,
            Some(controls),
            mode,
            |held, cells| Ok(receiver.accept(held, cells, accesses, controls)?),
        )
    }

    pub fn cancel_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_copy(destination, accesses, receiver, true, mode)
    }

    /// Settle both original accepted uses after actual copy completion.
    /// Their independent next synchronization boundaries are retained in
    /// the respective Cells, even after ordinary Flat or grant closure.
    pub fn finish_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_copy(destination, accesses, receiver, false, mode)
    }

    fn settle_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        receiver: &'static MaintenanceCopy,
        cancel: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if receiver.replay([self.id, destination.id], accesses, cancel)? {
            return Ok(());
        }
        let slices = receiver.slices(accesses)?;
        self.with_copy(destination, slices, receiver, None, mode, |held, cells| {
            Ok(receiver.settle(held, cells, accesses, cancel)?)
        })
    }

    /// Reopen only the original synchronized round on the exact live
    /// Holding in an Open Flat. Existing grants are not reissued.
    pub fn open_maintained(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        current: RootHolding<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<4, _>(
            expected,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                Ok(())
            },
            |held, cell| {
                self.check_right(
                    held,
                    expected,
                    current.reference(),
                    FlatRight::Maintain,
                    true,
                )?;
                Ok(cell.finish_maintenance(held, expected, id, after, ticket, current, false)?)
            },
        )
    }

    /// Release this exact synchronized round to the original prepaid
    /// return owner. An already Shutting Flat can use this exit without
    /// reopening ordinary admission.
    pub fn release_maintained(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        ticket: MaintenanceRequestId,
        current: RootHolding<FlatPermit>,
        release: RootHolding<FlatPermit>,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<6, _>(
            expected,
            mode,
            |plan| {
                ticket.plan(plan);
                current.plan(plan)?;
                release.plan(plan)?;
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| {
                self.check_right(
                    held,
                    expected,
                    current.reference(),
                    FlatRight::Maintain,
                    false,
                )?;
                self.check_right(
                    held,
                    expected,
                    release.reference(),
                    FlatRight::Release,
                    false,
                )?;
                receiver.check_empty(held)?;
                cell.finish_maintenance(held, expected, id, after, ticket, current, true)?;
                let state = self.locked(held)?;
                let disposition = state.remove(expected);
                receiver.receive(held, disposition);
                Ok(())
            },
        )
    }
}
