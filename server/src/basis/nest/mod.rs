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
mod region;
mod span;
pub(crate) mod view;

use crate::basis::pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess, UseTarget};
use crate::utils::{
    identity::treaty::{Generation, Key},
    sync::treaty::{TurnLock, TurnMode, TurnWorkspace},
};
use limen_treaty::model::NestRange;

use address::Address;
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
pub use exclusion::{Exclusion, ExclusionStorage};
pub use identity::NestLocator;
pub use identity::{DeckId, LinkId, NestId, PierId, QualificationId};
pub(crate) use memo::MemoSource;
pub use memo::{MemoId, MemoObservation, MemoStorage, Placement};
pub use qualification::Qualification;
use recovery::RecoveryState;
pub use recovery::{
    FaultNotice, RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput,
    RecoveryObservation, RecoveryRequestId, RecoveryRequests, RecoveryStorage, delivery,
};
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};
use view::ViewIndex;
pub use view::{
    ProjectRequest, ProtectRequest, ViewId, ViewObservation, ViewPhase, ViewProgress, ViewStorage,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Living,
    Closing,
    Draining,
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

/// Locate a target in a source window after checking the original Nest interval.
pub(crate) fn relative_source_range(
    span: NestRange,
    target: NestRange,
    granule: metal::model::PageSize,
) -> Result<metal::model::ByteRange, Error> {
    use metal::model::ByteOffset;
    if !span.covers(target) || !span.start().get().is_multiple_of(granule.get()) {
        return Err(Error::Scope);
    }
    let offset = target.start().distance(span.start()).ok_or(Error::Scope)?;
    ByteOffset::new(offset.get())
        .range(metal::model::ByteLength::new(target.length().get()))
        .ok_or(Error::Scope)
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
    address: Address,
    recovery: RecoveryState,
    entry: Entry,
    decks: Decks,
    view_index: ViewIndex,
}

enum Entry {
    Vacant(Option<Generation>),
    Occupied(Nest),
}
impl Entry {
    fn is_fresh(&self) -> bool {
        matches!(self, Self::Vacant(None))
    }
    fn current(&self) -> Option<&Nest> {
        match self {
            Self::Vacant(_) => None,
            Self::Occupied(nest) => Some(nest),
        }
    }
    fn get_mut(&mut self, id: NestId) -> Result<&mut Nest, Error> {
        match self {
            Self::Occupied(nest) if nest.id == id => Ok(nest),
            _ => Err(Error::Gone),
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Domain {
    FromRoot,
    Window(NestRange),
}
impl Domain {
    pub(crate) fn window(self) -> Option<NestRange> {
        match self {
            Self::FromRoot => None,
            Self::Window(range) => Some(range),
        }
    }
}
pub(crate) struct Nest {
    origin: super::pend::RootRef,
    id: NestId,
    domain: Domain,
    pub(crate) phase: Phase,
    seats: usize,
}
impl Nest {
    pub(crate) fn window(&self) -> Option<NestRange> {
        self.domain.window()
    }
    fn allows_continuation(&self) -> bool {
        self.phase == Phase::Living
            || (self.phase == Phase::Closing && matches!(self.domain, Domain::FromRoot))
    }
    pub(crate) fn close(&mut self) {
        if self.phase == Phase::Living {
            self.phase = Phase::Closing;
        }
    }
    pub(crate) fn begin_drain(&mut self) -> Result<(), Error> {
        if self.phase == Phase::Living {
            return Err(Error::State);
        }
        if self.seats != 0 {
            return Err(Error::Busy);
        }
        self.phase = Phase::Draining;
        Ok(())
    }
}
impl State {
    pub(crate) fn address(&self) -> &Address {
        &self.address
    }
    pub(crate) fn recovery(&self) -> &RecoveryState {
        &self.recovery
    }

    pub(crate) fn nest(&self, id: NestId) -> Result<&Nest, Error> {
        self.entry
            .current()
            .filter(|nest| nest.id == id)
            .ok_or(Error::Gone)
    }
    pub(crate) fn nest_mut(&mut self, id: NestId) -> Result<&mut Nest, Error> {
        self.entry.get_mut(id)
    }
    /// One bounded logical cleanup step. Each real native owner advances its
    /// own effects independently after this shared address closure.
    pub(crate) fn retirement_work(
        &mut self,
        nest: NestId,
    ) -> Result<(Option<MemoId>, Option<(SpanId, SpanPhase)>), Error> {
        let record = self.nest(nest)?;
        if record.phase != Phase::Draining || record.seats != 0 {
            return Err(Error::Busy);
        }
        let work = self.address.retirement_work()?;
        self.decks.drain_one(nest)?;
        Ok(work)
    }

    pub(crate) fn check_span_release(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.address.spans.observe(id)?;
        if span.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.address.memos.overlaps(span.range) {
            return Err(Error::Busy);
        }
        Ok(())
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
        let address = Address::new(spans, memos)?;
        let view_index = ViewIndex::new(views)?;
        let decks = Decks::new(decks, links)?;
        Ok(Self {
            state: TurnLock::new(State {
                address,
                recovery: RecoveryState::new(),
                entry: Entry::Vacant(None),
                decks,
                view_index,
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
                seats: record.seats,
            })
        })?
    }
}

impl crate::basis::nest::NestLocator<'_> {
    /// Inspect a bounded set of logical obligations. Native owners advance separately.
    pub fn advance_retirement(self) -> Result<Progress, Error> {
        let id = self.id();
        self.slot.state.acquire(|state| {
            match state.nest_mut(id)?.begin_drain() {
                Ok(()) => (),
                Err(Error::Busy) => return Ok(Progress::Pending),
                Err(error) => return Err(error),
            }
            if state.decks.drain_one(id)? {
                return Ok(Progress::Pending);
            }
            if !state.address.is_settled() {
                return Ok(Progress::Pending);
            }
            state.entry = Entry::Vacant(Some(id.generation));
            Ok(Progress::Retired)
        })?
    }
}
