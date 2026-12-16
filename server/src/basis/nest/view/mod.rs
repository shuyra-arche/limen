//! Independent Memo–Deck views, access changes and native withdrawal.

mod admission;
mod buffer;
pub(crate) use buffer::BufferPosition;
mod index;
mod retirement;
mod revision;

use super::{
    CustodyPosition, DeckId, DeckPermit, Error, LinkId, MemoId, MemoObservation, NestLocator,
    NestStorage, Phase, PierId, Placement, Qualification, State,
};
use crate::basis::{
    cell::{self, AdoptedUse, Rights, UseCandidate, UseConsumer, UseCursor, UseId},
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration},
};
use crate::utils::identity::treaty::Slot;
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
pub(crate) use admission::{
    ACTIVE_VIEW_PINS, ACTIVE_VIEW_TURNS, DeckViews, UNIT_VIEW_LIMIT, VIEW_PINS, VIEW_TURNS,
    ViewAdmission,
};
use core::ptr;
pub(super) use index::ViewIndex;
pub use index::ViewStorage;
use limen_treaty::model::NestRange;

use super::{NestId, ProtectCompletion, ProtectId, ViewRetirement, memo::Memo};
use crate::basis::pend::UseTarget;
use crate::utils::identity::treaty::Key;
pub(crate) use admission::PierAudience;
pub use revision::ProtectRequest;
use revision::{Protection, RevisionAccess};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectPosition {
    pub(crate) custody: CustodyPosition,
    pub(crate) local: Option<Slot>,
    pub(crate) view: ViewId,
}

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
enum ViewStage<Target> {
    Installing,
    Active,
    Protecting(Target),
    Removing(Option<Target>),
}

impl<Target> ViewStage<Target> {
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
    deck: DeckId,
    position: Key<()>,
}

impl ViewId {
    pub fn memo(self) -> MemoId {
        self.memo
    }
    pub fn deck(self) -> DeckId {
        self.deck
    }
    fn accepts_target(nest: NestId, target: UseTarget) -> bool {
        nest.use_identity::<Self>(target).is_some()
    }
    pub(crate) fn target(self) -> UseTarget {
        NestId::use_target::<Self>(Key::new(
            self.memo.nest(),
            self.position.slot(),
            self.position.generation(),
        ))
    }

    pub fn consumer(self) -> UseConsumer {
        UseConsumer(self.target())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewObservation {
    pub placement: Placement,
    pub range: NestRange,
    pub rights: Rights,
    pub access: UseId,
    pub revision: u64,
    pub target: Option<(u64, Rights)>,
    pub target_access: Option<UseId>,
    pub phase: ViewPhase,
}

/// Outcome of the infallible handoff of the original native preparation.
/// Internal installation may still need native work; idle external and
/// fixed providers can already have a completed effect.
pub(crate) enum Installation {
    Pending,
    Complete,
}

pub(crate) struct View {
    current: RevisionAccess,
    stage: ViewStage<Protection>,
    retirement: Option<&'static ViewRetirement>,
    authorization: Option<RegisteredUse>,
    qualification: &'static Qualification,
    // The owning Deck supplies the custody position and the View supplies the generation.
    pub(super) id: ViewId,
    span: Option<RegisteredUse>,
    custody: Slot,
    local: Option<Slot>,
}

impl View {
    fn installing(
        rights: Rights,
        access: AdoptedUse,
        authorization: Option<RegisteredUse>,
        span: Option<RegisteredUse>,
        effect: EffectPosition,
        qualification: &'static Qualification,
    ) -> Self {
        Self {
            current: RevisionAccess {
                rights,
                access,
                revision: 1,
            },
            authorization,
            span,
            id: effect.view,
            custody: effect.custody.slot,
            local: effect.local,
            qualification,
            stage: ViewStage::Installing,
            retirement: None,
        }
    }

    pub(crate) fn phase(&self) -> ViewPhase {
        self.stage.phase()
    }

    fn activate(&mut self) {
        self.stage.activate();
    }

    fn target(&self) -> Option<&Protection> {
        self.stage.target()
    }

    fn begin_protection(&mut self, target: Protection) {
        self.stage.begin_protection(target);
    }

    fn complete_protection(&mut self) -> Protection {
        self.stage.complete_protection()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.current.revision
    }

    pub(crate) fn rights(&self) -> Rights {
        self.current.rights
    }

    pub(crate) fn effect_position(&self) -> EffectPosition {
        EffectPosition {
            custody: CustodyPosition::new(self.id.deck(), self.custody),
            local: self.local,
            view: self.id,
        }
    }

    pub(crate) fn effect_slot(&self) -> Option<Slot> {
        self.local
    }

    fn protect_completion(&self, id: ViewId) -> Option<(ProtectId, &'static ProtectCompletion)> {
        let target = self.target()?;
        Some((
            ProtectId {
                view: id,
                revision: target.revision,
            },
            target.completion?,
        ))
    }
}

impl View {
    fn observation(&self, placement: Placement, range: NestRange) -> ViewObservation {
        ViewObservation {
            placement,
            range,
            rights: self.current.rights,
            access: self.current.access.id(),
            revision: self.current.revision,
            target: self.target().map(|target| (target.revision, target.rights)),
            target_access: self
                .target()
                .and_then(|target| target.replacement().map(AdoptedUse::id)),
            phase: self.phase(),
        }
    }
}

impl View {
    fn grants(&self) -> [Option<Registration>; 4] {
        [
            self.authorization.as_ref().map(RegisteredUse::locator),
            self.span.as_ref().map(RegisteredUse::locator),
            Some(self.current.access.registration()),
            self.target()
                .and_then(|target| target.replacement())
                .map(|access| access.registration()),
        ]
    }
}

pub(crate) struct ViewEdit<'a> {
    pub(crate) stack_payload: bool,
    memo: &'a mut Memo,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    view: &'a mut View,
}

impl ViewEdit<'_> {
    pub(crate) fn view(&self) -> &View {
        self.view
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
            self.memo.views.begin_removal();
        }
    }
}

/// The trusted address owner selects both endpoints. The receiving Deck
/// must still join the original Deck branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    pub(crate) memo: MemoId,
    pub(crate) deck: DeckId,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProjectRequest {
    pub fn deck(self) -> DeckId {
        self.deck
    }
}

pub(crate) type ProjectPosition = (MemoObservation, ViewId, Option<Registration>);

impl State {
    pub(crate) fn project_position(
        &mut self,
        request: ProjectRequest,
    ) -> Result<ProjectPosition, Error> {
        let deck = request.deck;
        if self.nest(deck.nest())?.phase != Phase::Living
            || self.deck(deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        let memo = self.address.memos.original(request.memo)?;
        let relation = memo.relation();
        if !memo.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.memo, deck)?.is_some() {
            return Err(Error::Conflict);
        }
        self.address.allows_new_effect(relation.range)?;
        relation
            .placement
            .check(self, deck.nest(), relation.range)?;
        let span = match relation.placement {
            Placement::Reserved(id) => self.address.spans.authorization(id)?,
            Placement::Standalone => None,
        };
        let id = self.view_index.prepare(request.memo, deck)?;
        Ok((relation, id, span))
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
        if memo.nest() != deck.nest() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            memo,
            deck,
            rights,
            permit,
        };
        self.state.acquire(|state| {
            state.project_position(request)?;
            Ok(request)
        })?
    }
}

impl View {
    pub(crate) fn adopt<'turn>(
        input: &UseCandidate,
        id: ViewId,
        audience: cell::Audience,
        qualification: &'static Qualification,
        permit: Option<HoldingAccess<DeckPermit>>,
        span: Option<Registration>,
        custody: CustodyPosition,
        effect: Option<Slot>,
        held: &mut crate::utils::sync::treaty::TurnAccess<'turn>,
        install: impl FnOnce(&mut crate::utils::sync::treaty::TurnAccess<'turn>) -> Installation,
    ) -> Result<Self, Error> {
        if custody.deck() != id.deck() {
            return Err(Error::Scope);
        }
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
        // All fallible admission is complete. The native owner transfers its
        // original effect, not a mutable logical View.
        let installation = install(held);
        let mut view = Self::installing(
            input.rights(),
            access,
            grant,
            span,
            EffectPosition {
                custody,
                local: effect,
                view: id,
            },
            qualification,
        );
        if matches!(installation, Installation::Complete) {
            view.activate();
        }
        Ok(view)
    }
}

impl State {
    pub(crate) fn link_view(&mut self, view: View) {
        let id = view.id;
        self.address
            .memos
            .original_mut(id.memo())
            .expect("retained Memo")
            .views
            .retain()
            .expect("preflighted additional View");
        self.link_view_record(view);
    }

    pub(in crate::basis::nest) fn link_first_view(&mut self, view: View) {
        let id = view.id;
        let memo = self.address.memos.original(id.memo()).expect("new Memo");
        assert_eq!(memo.views.counts(), (1, 1), "new Memo owns its first View");
        assert!(memo.views.head().is_none(), "first View has no predecessor");
        self.link_view_record(view);
    }

    pub(crate) fn unlink_view(&mut self, id: ViewId) {
        let next = self.view_index.original(id).expect("settled View").next;
        let memo = self
            .address
            .memos
            .original_mut(id.memo())
            .expect("retained Memo");
        memo.views.unlink(id, next);
        self.unlink_view_record(id);
    }

    /// A cooperative Unit may enter either shared installation only while all
    /// original views are stable. Walk the paid Deck list under the same Nest
    /// Turn as Unit publication/dispatch, without searching unrelated Memos.
    pub(crate) fn check_shared_dispatch(&mut self, deck: DeckId) -> Result<(), Error> {
        let mut cursor = self.deck(deck)?.view_head();
        while let Some(id) = cursor {
            let record = self.view_index.original(id)?;
            if record.view.phase() != ViewPhase::Active
                || !self.address.memos.original(id.memo())?.admits_project()
            {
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
        if edit.view.current.revision != revision {
            return Err(Error::State);
        }
        edit.remove();
        Ok(())
    }

    pub(crate) fn view_pier(&mut self, id: ViewId) -> Result<PierId, Error> {
        self.refresh_view(id)?
            .view
            .current
            .access
            .pier(id.deck())
            .ok_or(Error::Gone)
    }

    /// Borrow the original view and propagate its Memo's explicit closure.
    /// This can enter Removing and update K; it is not a read-only lookup.
    pub(in crate::basis::nest) fn refresh_view(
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
        let memo = self.address.memos.original_mut(id.memo())?;
        let (placement, range) = (memo.placement, memo.range);
        let view = &mut self.view_index.original_mut(id)?.view;
        Ok(ViewEdit {
            stack_payload: match placement {
                super::Placement::Standalone => false,
                super::Placement::Reserved(id) => {
                    let span = self.address.spans.observe(id)?;
                    span.phase == super::SpanPhase::Open
                        && span.mappable == range
                        && span
                            .range
                            .start()
                            .get()
                            .checked_add(metal::memory::mmu::internal::PAGE_BYTES)
                            == Some(range.start().get())
                }
            },
            memo,
            placement,
            range,
            view,
        })
    }

    pub(crate) fn view_observation(&mut self, id: ViewId) -> Result<ViewObservation, Error> {
        self.nest(id.memo().nest())?;
        let edit = self.refresh_view(id)?;
        Ok(edit.view.observation(edit.placement, edit.range))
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
            let memo = state.address.memos.original(id)?;
            Ok(memo.views.counts())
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
            let memo = state.address.memos.original(id)?;
            let Some(cursor) = after else {
                return Ok(memo.views.head());
            };
            if cursor.memo() != id {
                return Err(Error::Scope);
            }
            Ok(state.view_index.original(cursor)?.next)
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
        let range = original.range;
        if !original
            .view
            .current
            .access
            .admits_pier(id.deck(), source, reservation)
        {
            return Err(Error::Scope);
        }
        let memo = self.address.memos.original(id.memo())?;
        if !memo.admits_project() {
            return Err(Error::Shut);
        }
        let mut next = memo.views.head();
        while let Some(id) = next {
            let record = self.view_index.original(id)?;
            if record.view.phase() != ViewPhase::Active {
                return Err(Error::Busy);
            }
            next = record.next;
        }
        Ok(range)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/lifecycle.rs"]
mod tests;

impl crate::basis::nest::NestLocator<'static> {
    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Memo retirement as Unmap for the sole view. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        self,
        cursor: &mut UseCursor,
        consumer: UseConsumer,
        access: UseId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let nest = self.id();
        if !ViewId::accepts_target(nest, consumer.0) {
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
                // A live original UseRecord with no matching Memo
                // is an invariant failure, not a Gone completion receipt.
                let view = state
                    .view_target(binding.id(), consumer.0)
                    .ok_or(Error::Scope)?;
                let mut original = state.refresh_view(view).map_err(|_| Error::State)?;
                let owns = |original: &AdoptedUse| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.view.current.access)
                    && !original
                        .view
                        .target()
                        .and_then(|target| target.replacement())
                        .is_some_and(owns)
                {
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
