//! Ordinary sparse logical holdings of the unique physical disposition.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{ByteRange, PageCount, PageOffset, PageRange, PageSize, PhysicalRange};

use super::{
    cell::{
        self, AccessCursor, AccessId, AccessPreparation, Cell, CellConstruction, CellId, CellRef,
        CellReturn, ControlRef, MaintenanceExit, MaintenanceId, MaintenanceMode, MaintenancePhase,
        Rights,
    },
    pend::{self, BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess, HoldingLocator},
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
mod maintenance;
#[cfg(limen_cooperative)]
pub(crate) use maintenance::PAIR_MAINTENANCE_TURNS;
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
pub use control::MaintenanceControl;
#[cfg(limen_cooperative)]
pub(crate) use control::maintenance_successor;
pub use conversion::{ConversionReceipt, ConversionSource, FlatConversion};
pub use holding_request::{
    HoldingOperation, HoldingReceipt, HoldingRequest, HoldingRequestId, HoldingResult,
};
use maintenance::control;
#[cfg(test)]
pub(crate) use maintenance::while_copy_executing;
pub use maintenance::{
    MaintenanceAccess, MaintenanceCopy, MaintenanceOutcome, MaintenanceReceipt,
    MaintenanceReceiver, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
    MaintenanceResult, MaintenanceSlice, cancel_maintenance_offer,
};
use recoverable::Disposition;
pub use recoverable::{
    RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoveryConsent, RecoveryHolding, RecoveryIssue,
    RecoveryIssuer, RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryRole,
};
pub use recovery_cells::RecoveryReference;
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
        hold: HoldingAccess<FlatPermit>,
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
            let mut workspace = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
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
        transfer: HoldingAccess<FlatPermit>,
        hold: HoldingAccess<FlatPermit>,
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
            let mut workspace = TurnWorkspace::<{ 4 + 2 * HOLDING_TURNS }>::new();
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
        select: HoldingAccess<FlatPermit>,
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
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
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
        release: HoldingAccess<FlatPermit>,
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
            self.with_holding_plan::<{ 4 + HOLDING_TURNS }, _>(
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
        let original = self.prepare_holding(expected)?;
        let mut workspace = TurnWorkspace::<N>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan);
        extend(&mut plan)?;
        plan.acquire(mode, |held| {
            let cell = original.cell(held)?;
            apply(held, cell)
        })?
    }

    fn check_right(
        &self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        root: HoldingLocator<FlatPermit>,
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

    pub fn maintenance_phase(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.maintenance_phase(held, id)?)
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
            cell.maintenance_phase(held, id)?;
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
            let receiver = self
                .locked(held)?
                .original(expected)?
                .maintenance
                .and_then(|binding| binding.receiver)
                .ok_or(cell::Error::Scope)?;
            cell.check_maintenance_receiver(held, id, access, receiver.id())?;
            Ok(receiver)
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
            let phase = cell.maintenance_phase(held, id)?;
            if matches!(phase, MaintenancePhase::Draining { .. }) {
                return Ok((cell.advance_drain(held, id)?, false));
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
            Ok(unsafe { cell.finish_synchronization(held, id, after) }?)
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
        current: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 3 + HOLDING_TURNS }, _>(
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
                self.finish_maintenance_held(
                    held,
                    expected,
                    cell,
                    id,
                    after,
                    ticket,
                    Some(control::ordinary(current.reference())),
                    MaintenanceResult::Opened,
                )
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
        current: HoldingAccess<FlatPermit>,
        release: HoldingAccess<FlatPermit>,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_holding_plan::<{ 4 + 2 * HOLDING_TURNS }, _>(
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
                self.finish_maintenance_held(
                    held,
                    expected,
                    cell,
                    id,
                    after,
                    ticket,
                    Some(control::ordinary(current.reference())),
                    MaintenanceResult::Released,
                )?;
                let state = self.locked(held)?;
                let disposition = state.remove(expected);
                receiver.receive(held, disposition);
                Ok(())
            },
        )
    }
}
