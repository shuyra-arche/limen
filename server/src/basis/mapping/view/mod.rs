//! Independent Memo–Deck views, access changes and native withdrawal.

mod admission;
mod buffer;
pub(crate) use buffer::BufferPosition;
pub(super) mod map;
mod retirement;
mod revision;

use super::{DeckId, Error, LinkId, MemoId, NestStorage, PierId, Qualification, SpanId, State};
use crate::basis::{
    material::{self, Rights, grip},
    pend::{RegisteredUse, Registration},
};
use crate::utils::identity::treaty::{GenerationTable, Slot, TableStorage};
use crate::utils::index::list::Neighbours;

pub(crate) use admission::{
    ACTIVE_VIEW_PINS, ACTIVE_VIEW_TURNS, DeckViews, UNIT_VIEW_LIMIT, VIEW_PINS, VIEW_TURNS,
    ViewAdmission,
};

use limen_treaty::model::NestRange;

use super::{NestId, ProtectCompletion, ProtectId, ViewRetirement, memo::Memo};
use crate::basis::pend::UseTarget;
use crate::utils::identity::treaty::Key;
pub use revision::ProtectRequest;
use revision::Protection;

pub(in crate::basis::mapping) type Views = GenerationTable<'static, (), View>;

pub type ViewStorage<const N: usize> = TableStorage<View, N>;

/// The exact Memo and View positions relative to a retained Deck.
pub(crate) type ViewPositions = (Key<()>, Key<()>);

/// The exact View and its original local native position. The provider
/// owns the native material and keeps the original edit across polls.
pub(crate) type EffectPosition = (ViewId, Slot);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewPhase {
    Installing,
    Active,
    Protecting,
    Removing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewProgress {
    /// This revision had a synchronized native effect and open continuous
    /// gates at the joint check. Subsequent use has its own admission contract.
    Active,
    Pending,
    Removed,
}

/// The pending protection owns its material until commit or final withdrawal.
/// Changing phase alone must not discard this obligation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ViewStage<Target> {
    Installing,
    Active,
    Protecting(Target),
    Removing(Option<Target>),
}

impl<Target> ViewStage<Target> {
    // A read-only projection cannot take the pending material or change
    // which stages contain a protection.
    fn project<T>(&self, observe: impl FnOnce(&Target) -> T) -> ViewStage<T> {
        match self {
            Self::Installing => ViewStage::Installing,
            Self::Active => ViewStage::Active,
            Self::Protecting(target) => ViewStage::Protecting(observe(target)),
            Self::Removing(target) => ViewStage::Removing(target.as_ref().map(observe)),
        }
    }

    fn phase(&self) -> ViewPhase {
        match self {
            Self::Installing => ViewPhase::Installing,
            Self::Active => ViewPhase::Active,
            Self::Protecting(_) => ViewPhase::Protecting,
            Self::Removing(_) => ViewPhase::Removing,
        }
    }

    fn activate(&mut self) {
        assert!(matches!(self, Self::Installing));
        *self = Self::Active;
    }

    fn target(&self) -> Option<&Target> {
        match self {
            Self::Protecting(target) | Self::Removing(Some(target)) => Some(target),
            _ => None,
        }
    }

    // A pending target cannot be replaced or cancelled in place. The
    // current revision advances only when that target is consumed.
    fn protection(&self, current: u64) -> Option<(u64, &Target)> {
        let target = self.target()?;
        Some((
            revision::successor(current).expect("admitted successor"),
            target,
        ))
    }

    // Only compare stages of the same View and current revision. An
    // Installing or Active observation predates any target. Removing
    // freezes both the current access and any outstanding protection.
    fn retains_target(&self, observed: ViewPhase) -> bool {
        match observed {
            ViewPhase::Installing | ViewPhase::Active => self.target().is_none(),
            ViewPhase::Protecting => self.target().is_some(),
            ViewPhase::Removing => matches!(self, Self::Removing(_)),
        }
    }

    fn begin_protection(&mut self, target: Target) {
        assert!(matches!(self, Self::Active));
        *self = Self::Protecting(target);
    }

    fn complete_protection(&mut self) -> Target {
        assert!(
            matches!(self, Self::Protecting(_)),
            "preflighted protection"
        );
        let Self::Protecting(target) = core::mem::replace(self, Self::Active) else {
            unreachable!("preflighted protection")
        };
        target
    }

    /// True exactly once, so the original Memo's K decreases once.
    fn remove(&mut self) -> bool {
        if matches!(self, Self::Removing(_)) {
            return false;
        }
        let stage = core::mem::replace(self, Self::Removing(None));
        if let Self::Protecting(target) = stage {
            *self = Self::Removing(Some(target));
        }
        true
    }
}

/// One independently identified View between the exact endpoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewId {
    memo: MemoId,
    // Both endpoints belong to the same original Nest.
    deck: Key<()>,
    position: Key<()>,
}

impl ViewId {
    pub(in crate::basis::mapping) fn prepare(
        views: &Views,
        memo: MemoId,
        deck: DeckId,
    ) -> Result<Self, Error> {
        if memo.nest() != deck.nest() {
            return Err(Error::Scope);
        }
        let position = views.next_key().map_err(Error::reserve)?;
        Ok(Self::at(deck, (memo.local(), position)))
    }

    // A retained result fixes its exact Deck, even after both endpoints
    // have left the directory. Keep both local keys, including generations.
    pub(crate) fn positions(self, deck: DeckId) -> ViewPositions {
        assert_eq!(self.deck(), deck);
        (self.memo.local(), self.position)
    }

    pub(crate) fn at(deck: DeckId, (memo, position): ViewPositions) -> Self {
        Self {
            memo: MemoId::at(deck.nest(), memo),
            deck: deck.local(),
            position,
        }
    }
}

impl ViewId {
    pub fn memo(self) -> MemoId {
        self.memo
    }
    pub fn deck(self) -> DeckId {
        DeckId::at(self.memo.nest(), self.deck)
    }
    fn accepts_target(nest: NestId, target: UseTarget) -> bool {
        nest.use_identity::<Self>(target).is_some()
    }
    pub(crate) fn target(self) -> UseTarget {
        NestId::use_target::<Self>(self.position.in_scope(self.memo.nest()))
    }

    pub fn consumer(self) -> grip::Consumer {
        self.target()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewObservation {
    pub placement: Option<SpanId>,
    pub range: NestRange,
    pub rights: Rights,
    access: grip::Id,
    revision: u64,
    // A narrowing has no other access and can only target READ. A
    // widening names one additional use in the same original Cell.
    stage: ViewStage<Option<(Rights, Key<()>)>>,
}

impl ViewObservation {
    pub fn phase(&self) -> ViewPhase {
        self.stage.phase()
    }

    pub fn access(&self) -> grip::Id {
        self.access
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn target(&self) -> Option<(u64, Rights)> {
        self.stage
            .protection(self.revision)
            .map(|(next, other)| (next, other.map_or(Rights::READ, |(rights, _)| rights)))
    }

    pub fn target_access(&self) -> Option<grip::Id> {
        let (_, key) = (*self.stage.target()?)?;
        Some(self.access.cell().access(key))
    }
}

pub struct View {
    revision: u64,
    rights: Rights,
    access: grip::Access,
    // The issuing and projected selections both belong to this revision.
    audience: grip::Audience<2>,
    stage: ViewStage<Protection>,
    retirement: Option<&'static ViewRetirement>,
    // The Deck permit and the original Span each contribute their own
    // edge when present. A first View can have just the Span.
    deck_grant: Option<RegisteredUse>,
    span_grant: Option<RegisteredUse>,
    qualification: &'static Qualification,
    // Neither endpoint can be reclaimed or rebound until this View
    // leaves both lists. Cross-Turn callers still use full ViewIds.
    memo: Slot,
    deck: Slot,
    memo_links: Neighbours<Slot>,
    deck_links: Neighbours<Slot>,
    local: Option<Slot>,
}

impl View {
    fn connects(&self, id: ViewId) -> bool {
        self.memo == id.memo.local().slot() && self.deck == id.deck.slot()
    }

    pub(in crate::basis::mapping) fn cell(&self) -> crate::basis::cell::CellId {
        self.access.id().cell()
    }

    fn member(views: &mut Views, at: Slot) -> &mut View {
        let (key, _) = views.published_at(at.index()).expect("retained View");
        views.get_mut(key).expect("original member")
    }

    fn memo_links(views: &mut Views, at: Slot) -> &mut Neighbours<Slot> {
        &mut Self::member(views, at).memo_links
    }

    fn deck_links(views: &mut Views, at: Slot) -> &mut Neighbours<Slot> {
        &mut Self::member(views, at).deck_links
    }

    pub(crate) fn phase(&self) -> ViewPhase {
        self.stage.phase()
    }

    fn replacement(&self) -> Option<&grip::Access> {
        self.stage.target()?.replacement()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn rights(&self) -> Rights {
        self.rights
    }

    pub(crate) fn effect_slot(&self) -> Option<Slot> {
        self.local
    }

    pub(crate) fn effect_position(&self, view: ViewId) -> Result<EffectPosition, Error> {
        Ok((view, self.effect_slot().ok_or(Error::Scope)?))
    }

    fn protect_completion(&self, id: ViewId) -> Option<(ProtectId, &'static ProtectCompletion)> {
        let (revision, target) = self.stage.protection(self.revision)?;
        Some((ProtectId { view: id, revision }, target.completion?))
    }

    // Both application and withdrawal must complete the very same
    // successor at the very same receiver discovered before this Turn.
    fn check_completion(
        &self,
        id: ViewId,
        expected: Option<(ProtectId, &'static ProtectCompletion)>,
    ) -> Result<(), Error> {
        let key = |(ticket, receiver)| (ticket, core::ptr::from_ref(receiver));
        if self.protect_completion(id).map(key) != expected.map(key) {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn observation(&self, placement: Option<SpanId>, range: NestRange) -> ViewObservation {
        ViewObservation {
            placement,
            range,
            rights: self.rights,
            access: self.access.id(),
            revision: self.revision,
            stage: self
                .stage
                .project(|target| target.position(self.access.id())),
        }
    }

    // A provider without protection edits can use the original terms
    // only while the first revision still has no successor in flight.
    fn initial_rights(&self) -> Result<Rights, Error> {
        if self.revision != 1 || self.stage.target().is_some() {
            return Err(Error::State);
        }
        Ok(self.rights)
    }

    fn grants(&self) -> [Option<Registration>; 4] {
        [
            self.deck_grant.as_ref().map(RegisteredUse::locator),
            self.span_grant.as_ref().map(RegisteredUse::locator),
            Some(self.access.registration()),
            self.replacement().map(|access| access.registration()),
        ]
    }
}

/// A View cannot change its removing count independently of its Memo.
/// Keep the two original borrows together. Only consumers that need the
/// reservation look it up, under the same Nest Turn as both endpoints.
pub(crate) struct ViewEdit<'a> {
    memo: &'a mut Memo,
    view: &'a mut View,
    spans: &'a super::Lane<(), super::span::Span>,
    nest: NestId,
}

impl ViewEdit<'_> {
    pub(crate) fn range(&self) -> NestRange {
        self.memo.range
    }

    fn reservation(&self) -> Option<(Key<()>, &super::span::Span)> {
        self.spans.containing(self.range().start())
    }

    pub(super) fn placement(&self) -> Option<SpanId> {
        self.reservation()
            .map(|(position, _)| SpanId::at(self.nest, position))
    }

    pub(crate) fn stack_payload(&self) -> bool {
        self.reservation()
            .is_some_and(|(_, span)| span.is_stack_payload(self.range()))
    }

    pub(crate) fn view(&self) -> &View {
        self.view
    }

    /// Return the original terms for a provider that only installs and
    /// removes. The Memo and accepted access survive native withdrawal
    /// and cannot change before the last joint settlement.
    pub(crate) fn initial_extent(
        &self,
        id: ViewId,
        cell: &mut material::CellTurn<'_>,
    ) -> Result<(metal::model::PhysicalRange, Rights), Error> {
        let rights = self.view.initial_rights()?;
        let extent = self
            .view
            .access
            .original_extent(cell, id.consumer(), self.memo.bytes(), rights)
            .map_err(Error::Cell)?;
        Ok((extent, rights))
    }

    /// The native owner has confirmed this exact effect under the joined
    /// view gates. Only the original Installing view can activate.
    pub(crate) fn activate(&mut self) {
        self.view.stage.activate();
    }

    fn memo_open(&self) -> bool {
        self.memo.admits_project()
    }

    pub(crate) fn remove(&mut self) {
        if self.view.stage.remove() {
            self.memo.begin_removal();
        }
    }
}

// The two memberships of a live View. Both endpoints and the View stay
// published until unlink under the same Nest Turn. Only these private
// links use bare slots. Every incoming key is checked at all three owners.
impl State {
    fn view_id(&self, nest: NestId, position: Key<()>, view: &View) -> ViewId {
        let memo = self.memos.retained_key(view.memo).expect("retained Memo");
        let deck = self.decks.position(view.deck);
        ViewId {
            memo: MemoId::at(nest, memo),
            deck,
            position,
        }
    }

    pub(in crate::basis::mapping) fn follow_view(
        &self,
        nest: NestId,
        link: Option<Slot>,
    ) -> Option<ViewId> {
        self.nest(nest).ok()?;
        let (position, view) = self
            .views
            .published_at(link?.index())
            .expect("retained View link");
        Some(self.view_id(nest, position, view))
    }

    pub(in crate::basis::mapping) fn retained_view(&self, id: ViewId) -> Result<&View, Error> {
        self.memo(id.memo())?;
        self.deck(id.deck())?;
        self.views
            .get(id.position)
            .filter(|view| view.connects(id))
            .ok_or(Error::Gone)
    }

    fn memo_views(&self, head: Option<Slot>) -> impl Iterator<Item = (Key<()>, &View)> {
        let mut cursor = head;
        core::iter::from_fn(move || {
            let (key, view) = self
                .views
                .published_at(cursor?.index())
                .expect("retained Memo member");
            cursor = view.memo_links.next;
            Some((key, view))
        })
    }

    pub(crate) fn view_grants(&self, id: ViewId) -> Result<[Option<Registration>; 4], Error> {
        Ok(self.retained_view(id)?.grants())
    }

    pub(crate) fn view_target(&self, nest: NestId, target: UseTarget) -> Option<ViewId> {
        self.nest(nest).ok()?;
        let key = nest.use_identity::<ViewId>(target)?;
        let position = key.local();
        Some(self.view_id(nest, position, self.views.get(position)?))
    }

    pub(crate) fn at_endpoints(&self, memo: MemoId, deck: DeckId) -> Result<Option<ViewId>, Error> {
        let head = self.memo(memo)?.views.head();
        Ok(self
            .memo_views(head)
            .find(|(_, view)| view.deck == deck.local().slot())
            .map(|(key, view)| self.view_id(memo.nest(), key, view))
            .filter(|id| id.deck() == deck))
    }

    pub(in crate::basis::mapping) fn link_view(&mut self, id: ViewId, mut view: View) {
        assert!(view.connects(id));
        let at = id.position.slot();
        let memo = self.memo_mut(id.memo()).expect("retained address");
        // The first View is part of the initial Memo publication.
        assert!(
            memo.views.is_empty() || memo.admits_project(),
            "preflighted View"
        );
        let previous = memo.views.insert_after_head(at);
        let next = previous.and_then(|head| {
            self.views
                .published_at(head.index())
                .expect("original head")
                .1
                .memo_links
                .next
        });
        let deck_next = self
            .deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .prepend(at);
        let views = &mut self.views;
        view.memo_links = Neighbours::insert(views, at, previous, next, View::memo_links);
        view.deck_links = Neighbours::insert(views, at, None, deck_next, View::deck_links);
        views.publish_next(id.position, view);
    }

    fn unlink_view(&mut self, id: ViewId) -> View {
        let record = self.retained_view(id).expect("settled View");
        let (memo, deck) = (record.memo_links, record.deck_links);
        let at = id.position.slot();
        memo.unlink(&mut self.views, at, View::memo_links);
        deck.unlink(&mut self.views, at, View::deck_links);
        self.memo_mut(id.memo())
            .expect("retained Memo")
            .settle_view(at, memo.next);
        self.deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .unlink(at, deck.next);
        self.views
            .remove_settled(id.position)
            .expect("settled View")
    }

    pub(crate) fn next_deck_view_link(&self, id: ViewId) -> Result<Option<ViewId>, Error> {
        Ok(self.follow_view(id.memo().nest(), self.retained_view(id)?.deck_links.next))
    }
}

impl State {
    /// A cooperative Unit may enter either shared installation only while all
    /// original views are stable. Walk the paid Deck list under the same Nest
    /// Turn as Unit publication/dispatch, without searching unrelated Memos.
    pub(crate) fn check_shared_dispatch(&mut self, deck: DeckId) -> Result<(), Error> {
        let mut cursor = self.deck_view_head(deck)?;
        while let Some(id) = cursor {
            let view = self.retained_view(id)?;
            if view.phase() != ViewPhase::Active || !self.memo(id.memo())?.admits_project() {
                return Err(Error::Busy);
            }
            cursor = self.next_deck_view_link(id)?;
        }
        Ok(())
    }
    pub(crate) fn remove_view(&mut self, id: ViewId) -> Result<(), Error> {
        self.refresh_view(id)?.remove();
        Ok(())
    }

    pub(crate) fn close_revision(&mut self, id: ViewId, revision: u64) -> Result<(), Error> {
        let mut edit = self.refresh_view(id)?;
        if edit.view.revision != revision {
            return Err(Error::State);
        }
        edit.remove();
        Ok(())
    }

    pub(crate) fn initial_view_rights(&self, id: ViewId) -> Result<Rights, Error> {
        self.retained_view(id)?.initial_rights()
    }

    pub(crate) fn view_pier(&mut self, id: ViewId) -> Result<PierId, Error> {
        self.refresh_view(id)?
            .view
            .audience
            .selected_pier(id.deck())
            .ok_or(Error::Gone)
    }

    /// Borrow the original view and propagate its Memo's explicit closure.
    /// This can enter Removing and update K; it is not a read-only lookup.
    pub(in crate::basis::mapping) fn refresh_view(
        &mut self,
        id: ViewId,
    ) -> Result<ViewEdit<'_>, Error> {
        let mut edit = self.original_view(id)?;
        if !edit.memo_open() {
            edit.remove();
        }
        Ok(edit)
    }

    pub(super) fn original_view(&mut self, id: ViewId) -> Result<ViewEdit<'_>, Error> {
        self.deck(id.deck())?;
        let local = self.local_region(id.memo())?;
        let memo = self.memos.get_mut(local).ok_or(Error::Gone)?;
        let view = self
            .views
            .get_mut(id.position)
            .filter(|view| view.connects(id))
            .ok_or(Error::Gone)?;
        Ok(ViewEdit {
            memo,
            spans: &self.spans,
            nest: id.memo().nest(),
            view,
        })
    }

    pub(crate) fn view_observation(&mut self, id: ViewId) -> Result<ViewObservation, Error> {
        self.nest(id.memo().nest())?;
        let edit = self.refresh_view(id)?;
        Ok(edit.view.observation(edit.placement(), edit.range()))
    }

    pub(crate) fn revoke_view(
        &mut self,
        id: ViewId,
        authorization: Registration,
    ) -> Result<(), Error> {
        if !self.view_grants(id)?.contains(&Some(authorization)) {
            return Err(Error::Scope);
        }
        self.refresh_view(id)?.remove();
        Ok(())
    }
}

impl NestStorage {
    /// Snapshot of the stored revision, accesses and last recorded phase.
    /// An ancestor can already be closed while discovery is pending. Even
    /// Active is only diagnostic: a native step checks the live gates with
    /// the Cell and the original Nest, and a Unit enters via its Seat.
    /// Observation also propagates an explicitly closed Memo to this view.
    pub fn observe_view(&self, id: ViewId) -> Result<ViewObservation, Error> {
        self.state.acquire(|state| state.view_observation(id))?
    }

    /// Return K (views yet to enter Removing) and R (all unsettled views)
    /// from one observation of the original address relation.
    pub fn memo_view_counts(&self, id: MemoId) -> Result<(usize, usize), Error> {
        self.state.acquire(|state| {
            state.nest(id.nest())?;
            let memo = state.memo(id)?;
            Ok(memo.view_counts())
        })?
    }

    /// Read one live or withdrawing identity from the original Memo. Start
    /// with None. If a previously returned position retires, restart at the head.
    pub fn next_memo_view(
        &self,
        id: MemoId,
        after: Option<ViewId>,
    ) -> Result<Option<ViewId>, Error> {
        self.state.acquire(|state| {
            state.nest(id.nest())?;
            let memo = state.memo(id)?;
            let Some(cursor) = after else {
                return Ok(state.follow_view(id.nest(), memo.views.head()));
            };
            if cursor.memo() != id {
                return Err(Error::Scope);
            }
            Ok(state.follow_view(id.nest(), state.retained_view(cursor)?.memo_links.next))
        })?
    }
}

impl State {
    pub(crate) fn view_retained(&mut self, id: ViewId) -> Result<bool, Error> {
        match self.refresh_view(id) {
            Ok(_) => Ok(true),
            Err(Error::Gone) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// All current leaves at this address must be stable before we promise
    /// that no later installation or expansion can bypass the exclusion.
    pub(crate) fn exclusion_range(
        &mut self,
        id: ViewId,
        source: PierId,
        reservation: Option<LinkId>,
    ) -> Result<NestRange, Error> {
        let original = self.refresh_view(id)?;
        let range = original.range();
        if !original
            .view
            .audience
            .admits_pier(id.deck(), source, reservation)
        {
            return Err(Error::Scope);
        }
        let memo = self.memo(id.memo())?;
        if !memo.admits_project() {
            return Err(Error::Shut);
        }
        if self
            .memo_views(memo.views.head())
            .any(|(_, view)| view.phase() != ViewPhase::Active)
        {
            return Err(Error::Busy);
        }
        Ok(range)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/mapping/lifecycle.rs"]
mod tests;
