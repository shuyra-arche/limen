//! Logical address-space ownership and exact Deck identity.

mod address;
mod authority;
pub(crate) mod bond;
mod completion;
mod construction;
pub(crate) mod deck;
mod error;
mod exclusion;
pub(crate) mod identity;
mod memo;
mod qualification;
pub(crate) mod recovery;
mod span;
pub(crate) mod view;

use crate::basis::pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess, UseTarget};
use crate::utils::{
    identity::treaty::{Key, LocalPosition},
    index::space::Space,
    sync::treaty::{TurnLock, TurnMode, TurnWorkspace},
};
use limen_treaty::model::{NestAddress, NestRange};

pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{NestReserve, RevocationProgress};
pub(crate) use bond::SpanLocator;
pub use completion::{
    MemoRetired, MemoRetirement, ProtectCompletion, ProtectId, ProtectOutcome, ViewRetired,
    ViewRetirement,
};
pub(super) use construction::FoundingSeal;
pub use construction::{NestClose, NestDestination, NestManagement, NestOwner, NestPublication};
use deck::Decks;
pub use deck::{
    CustodyPosition, DeckClose, DeckObservation, DeckOperation, DeckPermit, DeckPublication,
    DeckRights, DeckStorage, LinkStorage, MemberStorage,
};
pub(crate) use deck::{DeckLocator, PreparedSeat, Seat};
pub(super) use deck::{
    DeriveSeal as DeckDeriveSeal, FoundingSeal as DeckFoundingSeal, IssueSeal as DeckIssueSeal,
};
pub use error::{DeliveryError, Error};
pub use exclusion::Exclusion;
pub use identity::NestLocator;
pub use identity::{DeckId, LinkId, NestId, PierId, QualificationId};
pub(crate) use memo::MemoSource;
pub use memo::{MemoId, MemoObservation, MemoStorage};
pub use qualification::Qualification;
use recovery::RecoveryState;
pub use recovery::{
    FaultNotice, RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput,
    RecoveryObservation, RecoveryRequestId, RecoveryRequests, RecoveryStorage, delivery,
};
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};
use view::Views;
pub use view::{
    ProjectRequest, ProtectRequest, ViewId, ViewObservation, ViewPhase, ViewProgress, ViewStorage,
};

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Pending,
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// Explicit Internal address window when supplied at construction.
    pub domain: Option<NestRange>,
    pub phase: Phase,
    /// Both prepared and published execution seats retain this generation.
    pub seats: usize,
}

impl NestId {
    pub(crate) fn use_target<K: 'static>(key: Key<Self>) -> UseTarget {
        let owner = key.scope();
        UseTarget::new::<K>(owner.scope, owner.generation, key.slot(), key.generation())
    }

    pub(crate) fn use_identity<K: 'static>(self, target: UseTarget) -> Option<Key<Self>> {
        let (slot, generation) = target.identity::<K>(self.scope, self.generation)?;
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
    spans: Space<(), span::Span>,
    memos: Space<(), memo::Memo>,
    span_after: NestAddress,
    memo_after: NestAddress,
    exclusions: &'static mut [Option<Exclusion>],
    recovery: RecoveryState,
    decks: Decks,
    views: Views,
}

pub(crate) struct Nest {
    origin: super::pend::RootRef,
    // The issuing NestStorage and this protected State need not share
    // an address. Its scope authenticates callers from other storage.
    scope: usize,
    // None delegates the window to the native root. Only that profile
    // can continue an existing reservation while Closing.
    domain: Option<NestRange>,
    pub(crate) phase: Phase,
}
impl Nest {
    pub(crate) fn window(&self) -> Option<NestRange> {
        self.domain
    }
    fn allows_continuation(&self) -> bool {
        self.phase == Phase::Living || (self.phase == Phase::Closing && self.domain.is_none())
    }
    pub(crate) fn close(&mut self) {
        self.phase.close();
    }
    fn begin_drain(&mut self, seats: usize) -> Result<(), Error> {
        self.phase.begin_drain(seats != 0)
    }
}
impl State {
    pub(crate) fn recovery(&self) -> &RecoveryState {
        &self.recovery
    }

    fn current_nest(&self) -> Option<NestId> {
        Some(NestId {
            scope: self.entry.state.as_ref()?.scope,
            generation: self.entry.generation.expect("published Nest"),
        })
    }

    pub(crate) fn nest(&self, id: NestId) -> Result<&Nest, Error> {
        self.entry
            .state
            .as_ref()
            .filter(|_| self.current_nest() == Some(id))
            .ok_or(Error::Gone)
    }

    pub(crate) fn nest_mut(&mut self, id: NestId) -> Result<&mut Nest, Error> {
        if self.current_nest() != Some(id) {
            return Err(Error::Gone);
        }
        self.entry.state.as_mut().ok_or(Error::Gone)
    }
    pub(crate) fn begin_drain(&mut self, id: NestId) -> Result<(), Error> {
        let seats = self.decks.seat_count();
        self.nest_mut(id)?.begin_drain(seats)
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
        let work = self.retire_address()?;
        self.decks.drain_one(nest)?;
        Ok(work)
    }
}

impl NestStorage {
    pub fn new<const S: usize, const M: usize, const P: usize, const C: usize, const A: usize>(
        spans: &'static mut SpanStorage<S>,
        memos: &'static mut MemoStorage<M>,
        views: &'static mut ViewStorage<P>,
        decks: &'static mut DeckStorage<C>,
        links: &'static mut LinkStorage<A>,
    ) -> Result<Self, Error> {
        let spans = Space::new((), spans).map_err(|_| Error::Capacity)?;
        let memos = Space::new((), memos).map_err(|_| Error::Capacity)?;
        let views = views.table(()).map_err(|_| Error::Capacity)?;
        let decks = Decks::new(decks, links)?;
        Ok(Self {
            state: TurnLock::new(State {
                spans,
                memos,
                span_after: NestAddress::new(0),
                memo_after: NestAddress::new(0),
                exclusions: &mut [],
                recovery: RecoveryState::new(),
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
        management: HoldingAccess<NestManagement>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ 1 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        management.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let id = management.resolve(held).map_err(Error::Pend)?.id();
            held.access(&self.state)
                .expect("original Nest")
                .nest_mut(id)?
                .close();
            Ok(())
        })?
    }
}

/// Both coordinates are byte offsets of equal width. Interpretation and
/// authority still require the selected Nest and its original live deck.
pub fn logical_range(range: metal::model::InternalRange) -> NestRange {
    use limen_treaty::model::NestAddress;
    NestRange::new(
        NestAddress::new(range.start().get()),
        NestAddress::new(range.end().get()),
    )
    .expect("equal-width coordinates preserve the nonempty interval")
}

/// Interpret the coordinate only. No Nest membership or grant is implied.
pub fn logical_address(address: metal::model::InternalAddress) -> limen_treaty::model::NestAddress {
    limen_treaty::model::NestAddress::new(address.get())
}

impl crate::basis::nest::NestLocator<'_> {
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

impl crate::basis::nest::NestLocator<'_> {
    /// Inspect a bounded set of logical obligations. Native owners advance separately.
    pub fn advance_retirement(self) -> Result<Progress, Error> {
        let id = self.id();
        self.slot.state.acquire(|state| {
            match state.begin_drain(id) {
                Ok(()) => (),
                Err(Error::Busy) => return Ok(Progress::Pending),
                Err(error) => return Err(error),
            }
            if state.decks.drain_one(id)? {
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
