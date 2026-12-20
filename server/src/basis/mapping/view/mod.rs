//! Independent Memo–Deck views, access changes and native withdrawal.

mod admission;
mod buffer;
pub(crate) use buffer::BufferPosition;
mod index;
mod retirement;
mod revision;

use super::{
    DeckId, DeckPermit, Error, LinkId, MemoId, MemoObservation, NestLocator, NestStorage, Phase,
    PierId, Qualification, SpanId, State,
};
use crate::basis::{
    material::{self, Rights, grip},
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration},
};
use crate::utils::identity::treaty::Slot;
use crate::utils::index::list::Neighbours;
use crate::utils::sync::treaty::{TurnMode, TurnPlan, TurnWorkspace};
pub(crate) use admission::{
    ACTIVE_VIEW_PINS, ACTIVE_VIEW_TURNS, DeckViews, UNIT_VIEW_LIMIT, VIEW_PINS, VIEW_TURNS,
    ViewAdmission,
};
use core::ops::ControlFlow;
use core::ptr;
pub(crate) use index::ViewPositions;
pub use index::ViewStorage;
pub(super) use index::Views;
use limen_treaty::model::NestRange;

use super::{NestId, ProtectCompletion, ProtectId, ViewRetirement, memo::Memo};
use crate::basis::pend::UseTarget;
use crate::utils::identity::treaty::Key;
pub use revision::ProtectRequest;
use revision::Protection;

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
    stage: ViewStage<Protection>,
    retirement: Option<&'static ViewRetirement>,
    authorization: Option<RegisteredUse>,
    qualification: &'static Qualification,
    span: Option<RegisteredUse>,
    // Neither endpoint can be reclaimed or rebound until this View
    // leaves both lists. Cross-Turn callers still use full ViewIds.
    memo: Slot,
    deck: Slot,
    memo_links: Neighbours<Slot>,
    deck_links: Neighbours<Slot>,
    local: Option<Slot>,
}

impl View {
    pub(crate) fn phase(&self) -> ViewPhase {
        self.stage.phase()
    }

    fn activate(&mut self) {
        self.stage.activate();
    }

    fn replacement(&self) -> Option<&grip::Access> {
        self.stage.target()?.replacement()
    }

    fn begin_protection(&mut self, target: Protection) {
        self.stage.begin_protection(target);
    }

    fn complete_protection(&mut self) -> Protection {
        self.stage.complete_protection()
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
}

impl View {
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
}

impl View {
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
            self.authorization.as_ref().map(RegisteredUse::locator),
            self.span.as_ref().map(RegisteredUse::locator),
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
        self.view.activate();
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

/// The trusted address owner selects both endpoints. The receiving Deck
/// must still join the original Deck branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    memo: MemoId,
    deck: Key<()>,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProjectRequest {
    pub(crate) fn new(
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        rights: Rights,
    ) -> Result<Self, Error> {
        if memo.nest() != deck.nest() {
            return Err(Error::Scope);
        }
        Ok(Self {
            memo,
            deck: deck.local(),
            rights,
            permit,
        })
    }

    pub(crate) fn memo(self) -> MemoId {
        self.memo
    }

    pub fn deck(self) -> DeckId {
        DeckId::at(self.memo.nest(), self.deck)
    }
}

/// The immutable Memo and its original Span grant cross native preparation
/// together. The prospective View key is valid only in the final Turn.
pub(crate) struct ProjectPosition<'a> {
    pub(super) request: &'a ProjectRequest,
    pub(super) memo: MemoObservation,
    pub(super) grant: Option<Registration>,
}

impl ProjectPosition<'_> {
    pub(crate) fn relation(&self) -> &MemoObservation {
        &self.memo
    }

    pub(crate) fn plan_span(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(grant) = self.grant {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        Ok(())
    }
}

impl State {
    pub(crate) fn project_position<'a>(
        &mut self,
        request: &'a ProjectRequest,
    ) -> Result<(ProjectPosition<'a>, ViewId), Error> {
        let deck = request.deck();
        if self.nest(deck.nest())?.phase != Phase::Living
            || self.deck(deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        let memo = self.memo(request.memo)?;
        let relation = memo.relation(request.memo, self);
        if !memo.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.memo, deck)?.is_some() {
            return Err(Error::Conflict);
        }
        self.allows_new_effect(relation.range)?;
        self.check_placement(deck.nest(), relation.placement, relation.range)?;
        let span = match relation.placement {
            Some(id) => self.span_authorization(id)?,
            None => None,
        };
        let id = ViewId::prepare(&self.views, request.memo, deck)?;
        Ok((
            ProjectPosition {
                request,
                memo: relation,
                grant: span,
            },
            id,
        ))
    }
}

impl NestStorage {
    pub fn prepare_project(
        &self,
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        rights: Rights,
    ) -> Result<ProjectRequest, Error> {
        let request = ProjectRequest::new(memo, deck, permit, rights)?;
        self.state.acquire(|state| {
            state.project_position(&request)?;
            Ok(request)
        })?
    }
}

impl View {
    pub(in crate::basis::mapping) fn adopt<'turn, N: super::Native<'turn>>(
        input: &grip::Hint,
        id: ViewId,
        audience: material::Audience,
        qualification: &'static Qualification,
        target: super::Destination<'_>,
        native: N,
        held: &mut crate::utils::sync::treaty::TurnAccess<'turn>,
    ) -> Result<Self, Error> {
        let work = native.check(held, &target, input)?;
        let (permit, span) = target.grants(id.deck(), held, input)?;
        qualification.check_open(held)?;
        if !audience.matches_scope(id.deck(), qualification.id()) {
            return Err(Error::Scope);
        }
        let allowed = input.check_prepared(held, audience).map_err(Error::Cell)?;
        if !allowed.matches_scope(id.deck(), qualification.id()) {
            return Err(Error::Scope);
        }
        let span = span
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let deck = permit
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let access = input
            .accept_after(
                held,
                id.consumer(),
                audience,
                &[span.as_ref(), deck.as_ref()],
            )
            .map_err(Error::Cell)?;
        let span = span.map(|prepared| prepared.publish(held));
        let deck = deck.map(|prepared| prepared.publish(held));
        let (grant, span) = match deck {
            Some(deck) => (Some(deck), span),
            None => (span, None),
        };
        // The provider returns the position it actually published. A
        // deferred activation must name a retained native effect. Immediate
        // activation may have one (idle device) or none (fixed root).
        let (local, stage) = match N::install(work, id, held) {
            ControlFlow::Break(slot) => (Some(slot), ViewStage::Installing),
            ControlFlow::Continue(slot) => (slot, ViewStage::Active),
        };
        Ok(Self {
            rights: input.rights(),
            access,
            revision: 1,
            authorization: grant,
            span,
            memo: id.memo.local().slot(),
            deck: id.deck.slot(),
            memo_links: Neighbours::EMPTY,
            deck_links: Neighbours::EMPTY,
            local,
            qualification,
            stage,
            retirement: None,
        })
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
            .access
            .pier(id.deck())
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

    /// Close this exact view while its committed revision still matches.
    /// An accepted Protect keeps both accesses until native retirement completes.
    pub fn unproject(&self, id: ViewId, revision: u64) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.nest(id.memo().nest())?;
            state.close_revision(id, revision)
        })?
    }

    /// Join the address owner with the additional Deck's Unproject holding
    /// to close the committed revision. Retirement survives the pier
    /// and keeps both sides of an in-flight protection until native withdrawal.
    pub fn unproject_authorized(
        &'static self,
        id: ViewId,
        revision: u64,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.memo().nest());
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.deck())
            {
                return Err(Error::Scope);
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.nest(binding.id())?;
            state.close_revision(id, revision)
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
            .access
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

impl crate::basis::mapping::NestLocator<'static> {
    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Memo retirement as Unmap for the sole view. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        self,
        cursor: &mut grip::Scan,
        consumer: grip::Consumer,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let nest = self.id();
        if !ViewId::accepts_target(nest, consumer) {
            return Err(Error::Scope);
        }
        let binding = self;
        let slot = cursor.slot();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell) = slot.together(held, binding.state());
            state.nest(binding.id())?;
            if cursor
                .check_consumer(&mut cell, consumer, access)
                .map_err(Error::Cell)?
            {
                // A live Cell registration requires its original Memo.
                // Its absence cannot certify completion.
                let view = state
                    .view_target(binding.id(), consumer)
                    .ok_or(Error::Scope)?;
                let mut original = state.refresh_view(view).map_err(|_| Error::State)?;
                let owns = |original: &grip::Access| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.view.access) && !original.view.replacement().is_some_and(owns) {
                    return Err(Error::State);
                }
                original.remove();
            }
            // The exact owner has accepted retirement or the original
            // record has gone. Only now may the discovery pass advance.
            cursor.acknowledge(&mut cell, access);
            Ok(())
        })?
    }
}
