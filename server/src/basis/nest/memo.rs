//! Address ownership and retirement of ordinary Memo relations.

use super::{
    Error, MemoRetirement, NestId, NestManagement, NestStorage, Phase, SpanId, ViewId, view::View,
};
use crate::{
    basis::{
        cell,
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::{cmp::Ordering, ptr};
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
pub struct MemoId(Key<NestId>);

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
        let slot = self
            .address
            .spans
            .next_memo_slot(id, self.address.memos.entries.capacity())?;
        let next = self
            .address
            .memos
            .entries
            .published_at(slot)
            .and_then(|(_, memo)| (memo.placement == Placement::Reserved(id)).then_some(memo.id));
        Ok((true, next))
    }

    pub(crate) fn memo_position(
        &mut self,
        deck: super::DeckId,
        placement: Placement,
        range: NestRange,
        recoverable: bool,
    ) -> Result<Insertion, Error> {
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
        self.view_index.prepare(memo, deck)
    }

    /// Publish the address and the first independently issued View under the same Nest Turn.
    pub(crate) fn publish_memo(
        &mut self,
        position: Insertion,
        placement: Placement,
        range: NestRange,
        target: cell::Slice,
        view: View,
    ) {
        self.address.memos.publish(
            position,
            Memo {
                id: view.id.memo(),
                target,
                placement,
                range,
                views: Views::first(),
                retirement: None,
            },
        );
        self.link_first_view(view);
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
                if state.nest(nest)?.phase != Phase::Living {
                    return Err(Error::Shut);
                }
                if state
                    .nest(nest)?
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
    pub(crate) target: cell::Slice,
    pub(in crate::basis::nest) views: Views,
    id: MemoId,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    pub(crate) retirement: Option<&'static MemoRetirement>,
}

/// K counts views outside Removing; R counts every unsettled view.
/// Explicit closure is independent: a closed Memo may still have K > 0.
pub(in crate::basis::nest) struct Views {
    head: Option<ViewId>,
    explicitly_closed: bool,
    not_removing: usize,
    retained: usize,
}

/// A read-only view of closure and the two exact view counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis::nest) enum MemoPhase {
    Open,
    Closing,
    Retiring,
    Settled,
}

impl Views {
    pub(super) fn head(&self) -> Option<ViewId> {
        self.head
    }
    /// Preserve the first retained View as the stable iteration head.
    pub(super) fn insert(&mut self, id: ViewId) -> Option<ViewId> {
        let head = self.head;
        if head.is_none() {
            self.head = Some(id)
        }
        head
    }
    pub(super) fn unlink(&mut self, id: ViewId, next: Option<ViewId>) {
        self.settle();
        if self.head == Some(id) {
            self.head = next
        }
        debug_assert_eq!(self.head.is_none(), self.retained == 0);
    }

    /// A new Memo is only established together with its first View.
    pub(in crate::basis::nest) const fn first() -> Self {
        Self {
            head: None,
            explicitly_closed: false,
            not_removing: 1,
            retained: 1,
        }
    }

    pub(in crate::basis::nest) fn counts(&self) -> (usize, usize) {
        (self.not_removing, self.retained)
    }

    pub(in crate::basis::nest) fn phase(&self) -> MemoPhase {
        debug_assert!(self.not_removing <= self.retained);
        match (self.not_removing, self.retained, self.explicitly_closed) {
            (_, 0, _) => MemoPhase::Settled,
            (0, _, _) => MemoPhase::Retiring,
            (_, _, true) => MemoPhase::Closing,
            _ => MemoPhase::Open,
        }
    }

    pub(in crate::basis::nest) fn close(&mut self) {
        self.explicitly_closed = true;
    }

    /// Add a further View, not a replacement for an emptied original Memo.
    pub(in crate::basis::nest) fn retain(&mut self) -> Result<(), Error> {
        if self.phase() != MemoPhase::Open {
            return Err(Error::Shut);
        }
        self.not_removing += 1;
        self.retained += 1;
        Ok(())
    }

    pub(in crate::basis::nest) fn begin_removal(&mut self) {
        assert!(self.not_removing > 0 && self.not_removing <= self.retained);
        self.not_removing -= 1;
    }

    pub(in crate::basis::nest) fn settle(&mut self) {
        assert!(
            self.retained > self.not_removing,
            "an original Removing view"
        );
        self.retained -= 1;
    }

    pub(in crate::basis::nest) fn admits_project(&self) -> bool {
        self.phase() == MemoPhase::Open
    }
}

impl Memo {
    pub(crate) fn admits_project(&self) -> bool {
        self.views.admits_project()
    }

    pub(crate) fn relation(&self) -> MemoObservation {
        MemoObservation {
            id: self.id,
            placement: self.placement,
            range: self.range,
            target: self.target,
        }
    }
}

pub struct MemoStorage<const CAPACITY: usize> {
    entries: [Entry<Memo>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> MemoStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for MemoStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(in crate::basis::nest) struct MemoIndex {
    retirement_after: NestAddress,
    scope: usize,
    entries: GenerationTable<'static, usize, Memo>,
    tree: Tree,
}

pub(super) fn compare(range: NestRange, existing: NestRange) -> Ordering {
    if range.end() <= existing.start() {
        Ordering::Less
    } else if range.start() >= existing.end() {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

impl MemoIndex {
    pub(in crate::basis::nest) fn new<const CAPACITY: usize>(
        storage: &'static mut MemoStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        let scope = ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            retirement_after: NestAddress::new(0),
            scope,
            entries,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(in crate::basis::nest) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(crate) fn close(&mut self, id: MemoId) -> Result<(), Error> {
        self.original_mut(id)?.views.close();
        Ok(())
    }

    pub(crate) fn next_retirement(&mut self) -> Option<MemoId> {
        let slot = self
            .tree
            .lower_bound(|slot| {
                let (_, memo) = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Memo");
                self.retirement_after.cmp(&memo.range.start())
            })
            .or_else(|| self.tree.first())?;
        let (_, memo) = self
            .entries
            .published_at(slot.index())
            .expect("indexed Memo");
        self.retirement_after = memo.range.end();
        Some(memo.id)
    }

    pub(crate) fn at(&self, address: NestAddress) -> Option<MemoObservation> {
        let slot = self.tree.find(|slot| {
            let (_, memo) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Memo");
            if address < memo.range.start() {
                Ordering::Less
            } else if address >= memo.range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Memo")
                .1
                .relation(),
        )
    }

    pub(crate) fn first_in(&self, span: SpanId, range: NestRange) -> Option<MemoId> {
        let slot = self.tree.lower_bound(|slot| {
            let memo = self
                .entries
                .published_at(slot.index())
                .expect("indexed Memo")
                .1;
            range.start().cmp(&memo.range.start())
        })?;
        let memo = self
            .entries
            .published_at(slot.index())
            .expect("indexed Memo")
            .1;
        (memo.placement == Placement::Reserved(span) && range.covers(memo.range)).then_some(memo.id)
    }

    fn position(&self, range: NestRange) -> Result<Insertion, Error> {
        self.tree
            .prepare(|slot| {
                let (_, memo) = self
                    .entries
                    .published_at(slot.index())
                    .expect("original indexed Memo");
                compare(range, memo.range)
            })
            .map_err(|_| Error::Conflict)
    }

    pub(super) fn conflict(&self, range: NestRange) -> Option<NestRange> {
        let slot = self.tree.find(|slot| {
            let (_, memo) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Memo");
            compare(range, memo.range)
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Memo")
                .1
                .range,
        )
    }

    pub(crate) fn overlaps(&self, range: NestRange) -> bool {
        self.position(range).is_err()
    }

    fn prepare(&self, nest: NestId) -> Result<MemoId, Error> {
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(MemoId(Key::new(nest, key.slot(), key.generation())))
    }

    fn publish(&mut self, position: Insertion, memo: Memo) {
        let id = memo.id;
        let reservation = self.entries.reserve().expect("preflighted Memo slot");
        let key = reservation.key();
        assert_eq!(id.0.slot(), key.slot());
        assert_eq!(id.0.generation(), key.generation());
        assert!(self.entries.publish(reservation, memo).is_ok());
        self.tree.insert(key.slot(), position);
    }

    fn key(&self, id: MemoId) -> Key<usize> {
        Key::new(self.scope, id.0.slot(), id.0.generation())
    }

    pub(crate) fn original(&self, id: MemoId) -> Result<&Memo, Error> {
        let key = self.key(id);
        self.entries
            .get(key)
            .filter(|memo| memo.id == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn original_mut(&mut self, id: MemoId) -> Result<&mut Memo, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|memo| memo.id == id)
            .ok_or(Error::Gone)
    }

    pub(in crate::basis::nest) fn settle(&mut self, id: MemoId) {
        let original = self.original(id).expect("retained Memo");
        assert_eq!(original.views.phase(), MemoPhase::Settled);
        assert!(
            original.views.head().is_none(),
            "every original View unlinked"
        );
        let key = self.key(id);
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original indexed Memo");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached Memo");
        self.entries.release(reclamation).expect("settled Memo");
    }
}

impl NestStorage {
    /// Inspect the exact retained address relation, including a partially
    /// installed or withdrawing Memo. Observation grants no access.
    pub fn observe_memo(&self, id: MemoId) -> Result<MemoObservation, Error> {
        self.state.acquire(|state| {
            state.nest(id.nest())?;
            Ok(state.address.memos.original(id)?.relation())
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
        let pos = self
            .address
            .spans
            .next_memo_slot(id, self.address.memos.entries.capacity())?;
        let map = self
            .address
            .memos
            .entries
            .published_at(pos)
            .and_then(|(_, m)| (m.placement == Placement::Reserved(id)).then_some(m.id));
        if let Some(map) = map {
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
            Ok(state.address.memos.at(address))
        })?
    }
}
