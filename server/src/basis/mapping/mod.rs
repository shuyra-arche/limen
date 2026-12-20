//! Combine reservations, placements and independently held Views.
//! Span and Memo occupy distinct lanes. A common Turn protects their
//! joint decisions along with the original Deck and any retained effects.

#[cfg(test)]
#[path = "../../../tests/basis/mapping/address.rs"]
mod address;
mod authority;
mod completion;
mod construction;
pub(crate) mod deck;
mod error;
mod exclusion;
pub(crate) mod identity;

mod memo;
pub mod nest;
pub mod pager;
mod qualification;
mod span;
pub(crate) mod view;

use crate::basis::pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess, UseTarget};
use crate::lane::{Lane, Ranged};
use crate::utils::{
    identity::treaty::{Key, LocalPosition},
    sync::treaty::{TurnLock, TurnMode, TurnWorkspace},
};
use identity::EntryId;
use limen_treaty::model::{NestAddress, NestRange};

pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{NestReserve, RevocationProgress};
pub use completion::{
    MemoRetired, MemoRetirement, ProtectCompletion, ProtectId, ProtectOutcome, ViewRetired,
    ViewRetirement,
};
pub use construction::{
    DeckClose, DeckPublication, NestClose, NestDestination, NestOwner, NestPublication,
};
pub(super) use construction::{DeckFoundingSeal, DeckIssueSeal, FoundingSeal};
use deck::Decks;
pub(super) use deck::DeriveSeal as DeckDeriveSeal;
pub use deck::{
    CustodyPosition, DeckObservation, DeckOperation, DeckPermit, DeckRights, DeckStorage,
    LinkStorage, MemberStorage,
};
pub(crate) use deck::{PreparedSeat, Seat};
pub use error::Error;
pub use exclusion::Exclusion;
pub use identity::NestLocator;
pub use identity::{DeckId, LinkId, NestId, PierId, QualificationId};
pub use memo::{MemoId, MemoObservation, MemoStorage};
use pager::Pager;
pub use qualification::Qualification;
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};
use view::Views;
pub use view::map::ProjectRequest;
pub(crate) use view::map::{Destination, MapPosition, Native, Placement, ProjectPosition};
pub use view::{ProtectRequest, ViewId, ViewObservation, ViewPhase, ViewProgress, ViewStorage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Living,
    Closing,
    Draining,
}

impl Phase {
    fn close(&mut self) {
        if *self == Self::Living {
            *self = Self::Closing;
        }
    }

    /// The owner supplies its exact private and admitted Seat obligations.
    fn begin_drain(&mut self, retained: bool) -> Result<(), Error> {
        if *self == Self::Living {
            return Err(Error::State);
        }
        if retained {
            return Err(Error::Busy);
        }
        *self = Self::Draining;
        Ok(())
    }
}

pub use super::Retirement as Progress;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// Explicit Internal address window when supplied at construction.
    pub domain: Option<NestRange>,
    pub phase: Phase,
    /// Both prepared and published execution seats retain this generation.
    pub seats: usize,
}

impl NestId {
    fn use_target<K: 'static>(key: Key<Self>) -> UseTarget {
        let owner = key.scope();
        UseTarget::new::<K>(
            owner.scope(),
            owner.generation(),
            key.slot(),
            key.generation(),
        )
    }

    fn use_identity<K: 'static>(self, target: UseTarget) -> Option<Key<Self>> {
        let (slot, generation) = target.identity::<K>(self.scope(), self.generation())?;
        Some(Key::new(self, slot, generation))
    }
}

/// Stable storage for the original Nest. Its identity remains discoverable
/// during Draining until the original whole-tree returns are acknowledged.
pub struct NestStorage {
    pub(crate) state: TurnLock<State>,
}

/// One Turn protects publication and all directories. Validate the parent
/// before splitting borrows: a Deck position alone carries no Nest generation.
/// Pending observations and requests may outlive the occupied entry.
pub(crate) struct State {
    entry: LocalPosition<Option<Nest>>,
    spans: Lane<(), span::Span>,
    memos: Lane<(), memo::Memo>,
    span_after: NestAddress,
    memo_after: NestAddress,
    exclusions: &'static mut [Option<Exclusion>],
    pager: Pager,
    decks: Decks,
    views: Views,
}

pub(crate) struct Nest {
    origin: super::pend::RootRef,
    // None delegates the window to the native root. Only that profile
    // can continue an existing reservation while Closing.
    layout: nest::Layout,
    pub(crate) phase: Phase,
}
impl Nest {
    pub(crate) fn window(&self) -> Option<NestRange> {
        self.layout.window()
    }
    pub(crate) fn is_open(&self) -> bool {
        self.phase == Phase::Living
    }
    pub(crate) fn allows_continuation(&self) -> bool {
        self.is_open() || (self.phase == Phase::Closing && self.window().is_none())
    }
    pub(crate) fn close(&mut self) {
        self.phase.close();
    }
    fn begin_drain(&mut self, seats: usize) -> Result<(), Error> {
        self.phase.begin_drain(seats != 0)
    }
}
impl State {
    fn matches_nest(&self, id: NestId) -> bool {
        self.entry.generation == Some(id.generation()) && id.storage().protects(self)
    }

    pub(crate) fn nest(&self, id: NestId) -> Result<&Nest, Error> {
        self.entry
            .state
            .as_ref()
            .filter(|_| self.matches_nest(id))
            .ok_or(Error::Gone)
    }

    pub(crate) fn nest_mut(&mut self, id: NestId) -> Result<&mut Nest, Error> {
        if !self.matches_nest(id) {
            return Err(Error::Gone);
        }
        self.entry.state.as_mut().ok_or(Error::Gone)
    }
    pub(crate) fn begin_drain(&mut self, id: NestId) -> Result<(), Error> {
        let seats = self.decks.seat_count();
        self.nest_mut(id)?.begin_drain(seats)
    }

    // Neither range layer outlives its parent. Keep the caller's exact
    // Nest issue through a lookup and check it before using a local key.
    fn local_region<T>(&self, id: EntryId<T>) -> Result<Key<()>, Error> {
        self.nest(id.nest())?;
        Ok(id.local())
    }

    fn next_region<T: Ranged<Coordinate = NestAddress>>(
        &self,
        nest: NestId,
        lane: &Lane<(), T>,
    ) -> Result<EntryId<T>, Error> {
        if self.nest(nest).is_err() {
            return Err(Error::Scope);
        }
        let key = lane.next_key().map_err(Error::reserve)?;
        Ok(EntryId::<T>::at(nest, key))
    }

    /// First fit in a previously restricted private window. A conflict
    /// advances past at least one retained entry, even while it is closing.
    pub(crate) fn stack_candidate(
        &self,
        window: NestRange,
        bytes: u64,
    ) -> Result<NestRange, Error> {
        use crate::basis::nest::{NoFit, first_fit};
        use metal::memory::mmu::internal::PAGE_BYTES;
        use metal::model::PageSize;
        first_fit(
            window,
            NestAddress::new(PAGE_BYTES),
            PageSize::new(PAGE_BYTES).expect("native page size"),
            bytes,
            |range| {
                self.spans
                    .conflict(range)
                    .or_else(|| self.memos.conflict(range))
            },
        )
        .map_err(|error| match error {
            NoFit::Scope => Error::Scope,
            NoFit::Capacity => Error::Capacity,
        })
    }

    fn address_settled(&self) -> bool {
        self.spans.is_empty() && self.memos.is_empty() && !self.has_exclusions()
    }

    /// One bounded logical cleanup step. Each real native owner advances its
    /// own effects independently after this shared address closure.
    pub(crate) fn retirement_work(
        &mut self,
        nest: NestId,
    ) -> Result<(Option<MemoId>, Option<(SpanId, SpanPhase)>), Error> {
        let record = self.nest(nest)?;
        if record.phase != Phase::Draining || self.decks.seat_count() != 0 {
            return Err(Error::Busy);
        }
        let memo = self.next_retiring_memo(nest);
        if let Some(id) = memo {
            self.close_memo(id)?;
        }
        let span = self
            .next_retiring_span(nest)
            .and_then(|(id, phase, range)| {
                (phase == SpanPhase::Open || self.memos.conflict(range).is_none())
                    .then_some((id, phase))
            });
        self.decks.drain_one()?;
        Ok((memo, span))
    }
}

impl NestStorage {
    fn protects(&self, state: &State) -> bool {
        self.state.holds_value_at(core::ptr::from_ref(state).addr())
    }

    pub fn new<const S: usize, const M: usize, const P: usize, const C: usize, const A: usize>(
        spans: &'static mut SpanStorage<S>,
        memos: &'static mut MemoStorage<M>,
        views: &'static mut ViewStorage<P>,
        decks: &'static mut DeckStorage<C>,
        links: &'static mut LinkStorage<A>,
    ) -> Result<Self, Error> {
        let spans = Lane::new((), spans).map_err(|_| Error::Capacity)?;
        let memos = Lane::new((), memos).map_err(|_| Error::Capacity)?;
        let views = views.table(()).map_err(|_| Error::Capacity)?;
        let decks = Decks::new(decks, links)?;
        Ok(Self {
            state: TurnLock::new(State {
                spans,
                memos,
                span_after: NestAddress::new(0),
                memo_after: NestAddress::new(0),
                exclusions: &mut [],
                pager: Pager::new(),
                entry: LocalPosition {
                    generation: None,
                    audience: (),
                    state: None,
                },
                decks,
                views,
            }),
        })
    }

    pub fn shut_empty(
        &self,
        management: HoldingAccess<NestId>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ 1 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        management.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let id = management.resolve(held).map_err(Error::Pend)?;
            held.access(&self.state)
                .expect("original Nest")
                .nest_mut(id)?
                .close();
            Ok(())
        })?
    }
}

impl crate::basis::mapping::NestLocator<'_> {
    pub fn observe(self) -> Result<Observation, Error> {
        let id = self.id();
        self.slot.state.acquire(|state| {
            let record = state.nest(id)?;
            Ok(Observation {
                domain: record.window(),
                phase: record.phase,
                seats: state.decks.seat_count(),
            })
        })?
    }
}

impl crate::basis::mapping::NestLocator<'_> {
    /// Inspect a bounded set of logical obligations. Native owners advance separately.
    pub fn advance_retirement(self) -> Result<Progress, Error> {
        let id = self.id();
        self.slot.state.acquire(|state| {
            match state.begin_drain(id) {
                Ok(()) => (),
                Err(Error::Busy) => return Ok(Progress::Pending),
                Err(error) => return Err(error),
            }
            if state.decks.drain_one()? {
                return Ok(Progress::Pending);
            }
            if !state.address_settled() {
                return Ok(Progress::Pending);
            }
            state.entry.state = None;
            Ok(Progress::Retired)
        })?
    }
}
