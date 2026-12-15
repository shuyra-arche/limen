//! Logical address-space ownership and exact Context identity.

mod address;
mod authority;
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
    identity::treaty::{Generation, Key},
    sync::treaty::{TurnLock, TurnMode, TurnWorkspace},
};
use limen_treaty::model::NestRange;

use address::Address;
pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{NestReserve, RevocationProgress};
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
pub(crate) use identity::NestLocator;
pub use identity::{DeckId, LinkId, NestId, PierId, QualificationId};
pub(crate) use memo::MemoSource;
pub use memo::{MemoId, MemoObservation, MemoStorage, Placement};
pub use qualification::Qualification;
use recovery::RecoveryState;
pub(crate) use recovery::SpanLocator;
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
    pub recoverable_refs: usize,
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
pub struct Nest {
    pub(crate) state: TurnLock<State>,
}

pub(crate) struct State {
    address: Address,
    recovery: RecoveryState,
    generation: Option<Generation>,
    record: Option<Record>,
    contexts: Decks,
    projection_index: ViewIndex,
}

pub(crate) struct Record {
    origin: super::pend::RootRef,
    pub(crate) id: NestId,
    pub(crate) domain: Option<NestRange>,
    pub(crate) phase: Phase,
    pub(crate) recoverable_refs: usize,
}

impl State {
    pub(crate) fn record(&self, id: NestId) -> Result<&Record, Error> {
        self.record
            .as_ref()
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }

    fn record_mut(&mut self, id: NestId) -> Result<&mut Record, Error> {
        self.record
            .as_mut()
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn shut_nest(&mut self, id: NestId) -> Result<(), Error> {
        let record = self.record_mut(id)?;
        if record.phase == Phase::Living {
            record.phase = Phase::Closing;
        }
        Ok(())
    }

    /// Enter the original draining phase only after the last retained
    /// execution has settled. Native retirement remains independently owned.
    pub(crate) fn begin_drain(&mut self, id: NestId) -> Result<(), Error> {
        let record = self.record_mut(id)?;
        if record.phase == Phase::Living {
            return Err(Error::State);
        }
        if record.recoverable_refs != 0 {
            return Err(Error::Busy);
        }
        record.phase = Phase::Draining;
        Ok(())
    }

    /// One bounded logical cleanup step. Each real native owner advances its
    /// own effects independently after this shared address closure.
    pub(crate) fn retirement_work(
        &mut self,
        nest: NestId,
    ) -> Result<(Option<MemoId>, Option<(SpanId, SpanPhase)>), Error> {
        let record = self.record(nest)?;
        if record.phase != Phase::Draining || record.recoverable_refs != 0 {
            return Err(Error::Busy);
        }
        let mapping = self.address.mappings.next_retirement();
        if let Some(id) = mapping {
            self.address.mappings.close(id)?;
        }
        let span = self
            .address
            .spans
            .next_retirement()
            .and_then(|(id, phase, range)| {
                (phase == SpanPhase::Open || !self.address.mappings.overlaps(range))
                    .then_some((id, phase))
            });
        self.drain_rootless_deck(nest)?;
        Ok((mapping, span))
    }

    pub(crate) fn check_span_release(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.address.spans.observe(id)?;
        if span.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.address.mappings.overlaps(span.range) {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

impl Nest {
    pub fn new<const S: usize, const M: usize, const P: usize, const C: usize, const A: usize>(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MemoStorage<M>,
        projections: &'static mut ViewStorage<P>,
        contexts: &'static mut DeckStorage<C>,
        associations: &'static mut LinkStorage<A>,
    ) -> Result<Self, Error> {
        let address = Address::new(spans, mappings)?;
        let projection_index = ViewIndex::new(projections)?;
        let contexts = Decks::new(contexts, associations)?;
        Ok(Self {
            state: TurnLock::new(State {
                address,
                recovery: RecoveryState::new(),
                generation: None,
                record: None,
                contexts,
                projection_index,
            }),
        })
    }

    pub fn observe(&self, id: NestId) -> Result<Observation, Error> {
        self.state.acquire(|state| {
            let record = state.record(id)?;
            Ok(Observation {
                domain: record.domain,
                phase: record.phase,
                recoverable_refs: record.recoverable_refs,
            })
        })?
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
                .shut_nest(id)
        })?
    }

    /// Inspect a bounded set of logical obligations. Native owners advance separately.
    pub fn advance_retirement(&self, id: NestId) -> Result<Progress, Error> {
        self.state.acquire(|state| {
            match state.begin_drain(id) {
                Ok(()) => (),
                Err(Error::Busy) => return Ok(Progress::Pending),
                Err(error) => return Err(error),
            }
            if state.drain_rootless_deck(id)? {
                return Ok(Progress::Pending);
            }
            if !state.address.spans.is_empty()
                || !state.address.mappings.is_empty()
                || state.has_exclusions()
            {
                return Ok(Progress::Pending);
            }
            state.record = None;
            Ok(Progress::Retired)
        })?
    }
}

/// Both coordinates are byte offsets of equal width. Interpretation and
/// authority still require the selected Nest and its original live context.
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
