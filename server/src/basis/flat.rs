//! Ordinary sparse logical holdings of the unique physical disposition.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{PageCount, PageOffset, PageRange, PageSize, PhysicalRange};

use super::cell::{self, Cell, CellConstruction, CellId, CellRef, CellReturn};
use crate::metal::{
    identity::treaty::{Entry, GenerationTable, Key, ReserveError},
    index::{Insertion, Link, Tree},
    sync::treaty::{TurnAcquireError, TurnLock, TurnMode, TurnWorkspace},
};

/// A permanent Flat namespace backed by the one original HoldingStorage.
/// Safe construction never reuses that storage; Holding slots have their
/// own generations. Reusable Flat instance storage is not yet admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlatId(usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingId(Key<FlatId>);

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
pub enum Error {
    Acquire(TurnAcquireError),
    Cell(cell::Error),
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

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}

struct Holding {
    range: PageRange,
    cell: Cell,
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
    phase: Phase,
    entries: GenerationTable<'static, FlatId, Holding>,
    tree: Tree,
}

/// A trusted kernel reference to one ordinary Flat. Public FlatPermit
/// admission and reusable Flat instance storage are separate contracts.
pub struct Flat {
    id: FlatId,
    pages: PageCount,
    granule: PageSize,
    state: TurnLock<State>,
}

impl State {
    fn check_open(&self) -> Result<(), Error> {
        if self.phase != Phase::Open {
            return Err(Error::Shut);
        }
        Ok(())
    }

    fn original(&self, expected: HeldAt) -> Result<&Holding, Error> {
        if expected.flat != expected.holding.0.scope() {
            return Err(Error::Scope);
        }
        self.entries
            .get(expected.holding.0)
            .filter(|holding| holding.range.start() == expected.start)
            .ok_or(Error::Gone)
    }

    fn prepare(&self, range: PageRange) -> Result<Insertion, Error> {
        self.check_open()?;
        let position = self.tree.prepare(|slot| {
            let existing = self.entries.published_at(slot.index()).expect("indexed Holding").1.range;
            if range.end() <= existing.start() {
                Ordering::Less
            } else if range.start() >= existing.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        }).map_err(|_| Error::Conflict)?;
        self.entries.check_reserve(1).map_err(reserve_error)?;
        Ok(position)
    }

    fn publish(&mut self, position: Insertion, range: PageRange, cell: Cell) -> HeldAt {
        let reservation = self.entries.reserve().expect("preflighted Holding slot");
        let key = reservation.key();
        assert!(self.entries.publish(reservation, Holding { range, cell }).is_ok());
        self.tree.insert(key.slot(), position);
        HeldAt { flat: key.scope(), start: range.start(), holding: HoldingId(key) }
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

impl Flat {
    pub fn new<const CAPACITY: usize>(
        pages: PageCount,
        granule: PageSize,
        storage: &'static mut HoldingStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 || pages.get() == 0 {
            return Err(Error::Capacity);
        }
        let id = FlatId(ptr::from_ref(storage).addr());
        let entries = GenerationTable::new(id, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            id,
            pages,
            granule,
            state: TurnLock::new(State {
                phase: Phase::Open,
                entries,
                tree: Tree::new(&mut storage.links),
            }),
        })
    }

    pub fn id(&self) -> FlatId {
        self.id
    }

    pub fn phase(&self) -> Result<Phase, Error> {
        Ok(self.state.acquire(|state| state.phase)?)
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
        self.state.acquire(|state| {
            Ok(state.original(expected)?.cell.reference())
        })?
    }

    pub fn inspect(&self, at: PageOffset) -> Result<Option<HoldingInfo>, Error> {
        if at.get() >= self.pages.get() {
            return Err(Error::Scope);
        }
        self.state.acquire(|state| {
            let Some(slot) = state.tree.find(|slot| {
                let range = state.entries.published_at(slot.index()).expect("indexed Holding").1.range;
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
            let (key, holding) = state.entries.published_at(slot.index()).expect("indexed Holding");
            Ok(Some(HoldingInfo {
                held: HeldAt { flat: self.id, start: holding.range.start(), holding: HoldingId(key) },
                range: holding.range,
                cell: holding.cell.id(),
                physical: holding.cell.physical(),
            }))
        })?
    }

    /// Transfer the actual unique disposition directly from its original
    /// construction into a prepaid Holding. Failure leaves it in place.
    pub fn hold(
        &self,
        at: PageOffset,
        source: &CellConstruction,
        id: CellId,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        let cell = source.disposition(id)?;
        let range = self.range(at, cell)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("target Flat");
        source.plan_disposition(&mut plan);
        cell.slot().plan(&mut plan);
        plan.acquire(mode, |held| {
            let position = held.access(&self.state).expect("target Flat").prepare(range)?;
            let disposition = source.take_disposition(held, cell)?;
            let state = held.access(&self.state).expect("target Flat");
            Ok(state.publish(position, range, disposition))
        })?
    }

    /// The two actual Flat states and original Cell are jointly protected.
    /// No new physical access, source allocation or grant is created.
    pub fn transfer(
        &self,
        expected: HeldAt,
        target: &Self,
        at: PageOffset,
        mode: TurnMode,
    ) -> Result<HeldAt, Error> {
        if self.id == target.id {
            return Err(Error::Scope);
        }
        let cell = self.reference(expected)?;
        let range = target.range(at, cell)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("source Flat");
        plan.insert(&target.state).expect("target Flat");
        cell.slot().plan(&mut plan);
        plan.acquire(mode, |held| {
            cell.check_open(held)?;
            let (source, destination) = held.access_pair(&self.state, &target.state).expect("original Flats");
            source.check_open()?;
            if source.original(expected)?.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            let position = destination.prepare(range)?;
            let original = source.remove(expected);
            Ok(destination.publish(position, range, original))
        })?
    }

    /// Permanently shut the physical admission and move the exact Cell to
    /// its prepaid independent return position in the same joint commit.
    /// The logical interval can be reused immediately; physical RAM cannot.
    pub fn release(
        &self,
        expected: HeldAt,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let cell = self.reference(expected)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("source Flat");
        cell.slot().plan(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            receiver.check_empty(held)?;
            let state = held.access(&self.state).expect("source Flat");
            if state.phase == Phase::Retired || state.original(expected)?.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            // Shut only after every other precondition has been checked.
            cell.check_open(held)?;
            let state = held.access(&self.state).expect("source Flat");
            let original = state.remove(expected);
            original.shut_disposition(held).expect("preflighted open Cell");
            receiver.receive(held, original);
            Ok(())
        })?
    }

    /// Close new holding/transfer admission. Actual release of each
    /// remaining Holding is the same original disposition handoff.
    pub fn begin_delete(&self) -> Result<(), Error> {
        self.state.acquire(|state| {
            match state.phase {
                Phase::Open => state.phase = Phase::Shutting,
                Phase::Shutting => {}
                Phase::Retired => return Err(Error::Gone),
            }
            Ok(())
        })?
    }

    /// Advance the original shutdown by transferring one actual remaining
    /// Holding into the provided prepaid return position. A full receiver
    /// or Busy acquisition leaves the original indexed Holding intact.
    /// Retired here describes the Flat, not all independent Cell refunds.
    pub fn advance_retirement(
        &self,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<Option<CellId>, Error> {
        let next = self.state.acquire(|state| {
            if state.phase == Phase::Open {
                return Err(Error::Scope);
            }
            let Some(slot) = state.tree.first() else {
                state.phase = Phase::Retired;
                return Ok(None);
            };
            let (key, holding) = state.entries.published_at(slot.index()).expect("indexed Holding");
            let expected = HeldAt {
                flat: self.id,
                start: holding.range.start(),
                holding: HoldingId(key),
            };
            Ok(Some((expected, holding.cell.id())))
        })??;
        let Some((expected, id)) = next else {
            return Ok(None);
        };
        self.release(expected, receiver, mode)?;
        Ok(Some(id))
    }
}
