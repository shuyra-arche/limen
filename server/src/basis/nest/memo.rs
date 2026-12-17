//! Address ownership and retirement of ordinary Memo relations.

use super::{
    Error, MemoRetirement, NestId, NestManagement, NestStorage, Phase, SpanId, ViewId,
    region::{RegionStorage, Regions},
    view::View,
};
use crate::{
    basis::{
        cell,
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::{
        identity::treaty::{Key, Slot},
        index::{
            list::Members,
            space::{Insertion, Ranged},
        },
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::ptr;
use limen_treaty::model::{NestAddress, NestRange};

/// Additional source obligations held through the same Memo publication.
pub(crate) trait MemoSource {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error>;
    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        slice: cell::Slice,
    ) -> Result<(), Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoId(pub(super) Key<NestId>);

impl MemoId {
    pub fn nest(self) -> NestId {
        self.0.scope()
    }
}

/// Address ownership selected by the caller for this Memo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    Standalone,
    Reserved(SpanId),
}

impl From<SpanId> for Placement {
    fn from(span: SpanId) -> Self {
        Self::Reserved(span)
    }
}

impl super::State {
    /// Advance the bounded logical retirement cursor without exposing its storage.
    pub(crate) fn revoked_span_memo(
        &mut self,
        nest: NestId,
        id: SpanId,
    ) -> Result<(bool, Option<MemoId>), Error> {
        self.nest(nest)?;
        let span = self.address.spans.observe(id)?;
        if span.phase != super::SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.address.memos.first_in(id, span.range).is_none() {
            return Ok((false, None));
        }
        Ok((true, self.next_span_memo(id)?))
    }

    fn next_span_memo(&mut self, id: SpanId) -> Result<Option<MemoId>, Error> {
        let records = &self.address.memos;
        let slot = self.address.spans.next_memo_slot(id, records.capacity())?;
        Ok(records.published_at(slot).and_then(|(key, memo)| {
            (memo.placement == Placement::Reserved(id)).then_some(MemoId(key))
        }))
    }

    pub(crate) fn memo_position(
        &mut self,
        deck: super::DeckId,
        placement: Placement,
        range: NestRange,
        recoverable: bool,
    ) -> Result<Insertion<NestAddress>, Error> {
        if self.nest(deck.nest())?.phase == Phase::Draining
            || self.deck(deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        self.address.allows_new_effect(range)?;
        placement.check(self, deck.nest(), range)?;
        if let Placement::Reserved(span) = placement
            && self.address.spans.is_recoverable(span)? != recoverable
        {
            return Err(Error::Scope);
        }
        self.address.memos.position(range)
    }

    pub(crate) fn prepare_memo(&self, deck: super::DeckId) -> Result<ViewId, Error> {
        let memo = self.address.memos.prepare(deck.nest())?;
        ViewId::prepare(&self.views, memo, deck)
    }

    /// Publish the address and the first independently issued View under the same Nest Turn.
    pub(crate) fn publish_memo(
        &mut self,
        position: Insertion<NestAddress>,
        placement: Placement,
        id: ViewId,
        view: View,
    ) {
        if self.recovered_placement(placement) {
            self.recovery.charge_memo();
        }
        let range = position.range();
        self.address.memos.insert(
            id.memo().0,
            position,
            Memo {
                placement,
                range,
                views: Members::new(),
                gate: ProjectGate::new(),
                retirement: None,
            },
        );
        self.link_view(id, view);
    }

    // The Span cannot be withdrawn or reused while any Memo overlaps it.
    // Ordinary Map (including a one-shot ResidentPage) never pays this charge.
    fn recovered_placement(&self, placement: Placement) -> bool {
        matches!(placement, Placement::Reserved(span)
            if self.address.spans.is_recoverable(span).expect("original Span"))
    }

    pub(super) fn settle_memo(&mut self, id: MemoId) {
        let placement = self.address.memos.settle(id);
        if self.recovered_placement(placement) {
            self.recovery.release_memo();
        }
    }
}

impl Placement {
    pub(crate) fn check(
        self,
        state: &mut super::State,
        nest: NestId,
        range: NestRange,
    ) -> Result<(), Error> {
        let parent = state.nest(nest)?;
        if parent.phase != Phase::Living
            && !(parent.allows_continuation() && matches!(self, Self::Reserved(_)))
        {
            return Err(Error::Shut);
        }
        match self {
            Self::Reserved(span) => state.address.spans.check_map(span, range),
            Self::Standalone => {
                if parent
                    .domain
                    .window()
                    .is_some_and(|domain| !domain.covers(range))
                {
                    return Err(Error::Scope);
                }
                state.address.spans.position(range).map(|_| ())
            }
        }
    }
}

/// The relation retained by the address owner from Map through settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoObservation {
    pub id: MemoId,
    pub placement: Placement,
    pub range: NestRange,
    pub target: cell::Slice,
}

pub(crate) struct Memo {
    pub(super) views: Members<Slot>,
    gate: ProjectGate,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    pub(crate) retirement: Option<&'static MemoRetirement>,
}

/// Explicit closure may precede any withdrawal. A View contributes to
/// the removing subset from the first accepted withdrawal until unlink.
pub(super) struct ProjectGate {
    closed: bool,
    removing: usize,
}

impl ProjectGate {
    pub(super) fn new() -> Self {
        Self {
            closed: false,
            removing: 0,
        }
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    pub(super) fn counts(&self, retained: usize) -> (usize, usize) {
        (
            retained
                .checked_sub(self.removing)
                .expect("removing subset"),
            retained,
        )
    }

    pub(super) fn admits(&self, retained: usize) -> bool {
        !self.closed && self.removing < retained
    }

    pub(super) fn begin_removal(&mut self, retained: usize) {
        assert!(self.removing < retained);
        self.removing += 1;
    }

    pub(super) fn settle(&mut self) {
        self.removing = self
            .removing
            .checked_sub(1)
            .expect("original Removing View");
    }
}

impl Memo {
    pub(super) fn view_counts(&self) -> (usize, usize) {
        self.gate.counts(self.views.len())
    }

    pub(super) fn begin_removal(&mut self) {
        self.gate.begin_removal(self.views.len())
    }

    pub(super) fn settle_view(&mut self, id: Slot, next: Option<Slot>) {
        self.gate.settle();
        self.views.unlink(id, next);
    }

    pub(crate) fn admits_project(&self) -> bool {
        self.gate.admits(self.views.len())
    }

    /// All Views admit the same byte interval. The head remains retained
    /// through Removing, and the last unlink retires this Memo in the same Turn.
    pub(super) fn target(&self, views: &super::Views) -> cell::Slice {
        let head = self.views.head().expect("retained Memo has a View");
        views
            .published_at(head.index())
            .expect("retained View")
            .1
            .slice()
    }

    pub(super) fn relation(&self, id: MemoId, views: &super::Views) -> MemoObservation {
        MemoObservation {
            id,
            placement: self.placement,
            range: self.range,
            target: self.target(views),
        }
    }
}

impl Ranged for Memo {
    type Coordinate = NestAddress;

    fn range(&self) -> NestRange {
        self.range
    }
}

pub struct MemoStorage<const N: usize>(pub(super) RegionStorage<Memo, N>);

impl<const N: usize> MemoStorage<N> {
    pub const fn new() -> Self {
        Self(RegionStorage::new())
    }
}

impl<const N: usize> Default for MemoStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl Regions<Memo> {
    pub(crate) fn close(&mut self, id: MemoId) -> Result<(), Error> {
        self.original_mut(id)?.gate.close();
        Ok(())
    }

    pub(crate) fn next_retirement(&mut self) -> Option<MemoId> {
        self.next_region().map(|(key, _)| MemoId(key))
    }

    pub(super) fn at(&self, address: NestAddress) -> Option<(MemoId, &Memo)> {
        self.covering(address)
            .map(|(key, memo)| (MemoId(key), memo))
    }

    pub(crate) fn first_in(&self, span: SpanId, range: NestRange) -> Option<MemoId> {
        let (key, memo) = self.at_or_after(range.start())?;
        (memo.placement == Placement::Reserved(span) && range.covers(memo.range))
            .then_some(MemoId(key))
    }

    pub(crate) fn overlaps(&self, range: NestRange) -> bool {
        self.position(range).is_err()
    }

    fn prepare(&self, nest: NestId) -> Result<MemoId, Error> {
        self.next_key(nest).map(MemoId)
    }

    pub(crate) fn original(&self, id: MemoId) -> Result<&Memo, Error> {
        self.get(id.0)
    }

    pub(crate) fn original_mut(&mut self, id: MemoId) -> Result<&mut Memo, Error> {
        self.get_mut(id.0)
    }

    fn settle(&mut self, id: MemoId) -> Placement {
        let original = self.original(id).expect("retained Memo");
        assert_eq!(original.view_counts(), (0, 0));
        assert!(
            original.views.head().is_none(),
            "every original View unlinked"
        );
        let placement = original.placement;
        self.remove(id.0);
        placement
    }
}

impl NestStorage {
    /// Inspect the exact retained address relation, including a partially
    /// installed or withdrawing Memo. Observation grants no access.
    pub fn observe_memo(&self, id: MemoId) -> Result<MemoObservation, Error> {
        self.state.acquire(|state| {
            state.nest(id.nest())?;
            Ok(state.address.memos.original(id)?.relation(id, &state.views))
        })?
    }
}

impl NestStorage {
    /// Observe the final release of the exact address relation.
    pub fn observe_retirement(
        &'static self,
        id: MemoId,
        receiver: &'static MemoRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = super::NestLocator::new(self, id.nest());
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            state.nest(binding.id())?;
            let memo = state.address.memos.original(id)?;
            if memo
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, ())?;
            held.access(binding.state())
                .expect("original Nest")
                .address
                .memos
                .original_mut(id)
                .expect("validated original Memo")
                .retirement = Some(receiver);
            Ok(())
        })?
    }

    /// Close the original Memo and attach its one-shot retirement receiver.
    pub fn unmap_observed(
        &self,
        management: HoldingAccess<NestManagement>,
        id: MemoId,
        receipt: &'static MemoRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut ws = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = ws.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Nest");
        receipt.plan(&mut plan);
        management.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !management
                .resolve(held)
                .map_err(Error::Pend)?
                .owns(id.nest())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            state.nest(id.nest())?;
            let record = state.address.memos.original(id)?;
            if record.retirement.is_some_and(|r| !ptr::eq(r, receipt)) {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, ())?;
            let state = held.access(&self.state).expect("Nest");
            state
                .address
                .memos
                .original_mut(id)
                .expect("original Memo")
                .retirement = Some(receipt);
            state.address.memos.close(id)?;
            Ok(())
        })?
    }

    /// Retirement is a one-way decision. The original address index and
    /// access are retained even if installation never finished.
    pub fn begin_unmap(&self, id: MemoId) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.nest(id.nest())?;
            state.address.memos.close(id)
        })?
    }
}

impl super::State {
    pub(in crate::basis::nest) fn close_next_source_memo(
        &mut self,
        id: SpanId,
    ) -> Result<(), Error> {
        if let Some(map) = self.next_span_memo(id)? {
            self.address.memos.close(map)?;
        }
        Ok(())
    }
}

impl crate::basis::nest::NestLocator<'_> {
    /// Look up one byte in the original half-open address index. A Span
    /// reservation or a vacant slot has no Memo target.
    pub fn memo_at(self, address: NestAddress) -> Result<Option<MemoObservation>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            state.nest(nest)?;
            Ok(state
                .address
                .memos
                .at(address)
                .map(|(id, memo)| memo.relation(id, &state.views)))
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/memo.rs"]
mod tests;
