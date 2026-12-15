//! Independent Memo–Context projections, access changes and native withdrawal.

mod admission;
mod authority;
mod buffer;
pub(crate) use buffer::BufferPosition;
mod effect;
mod index;
mod record;
mod retirement;
mod revision;

use super::{
    CustodyPosition, DeckId, DeckPermit, Error, LinkId, MemoId, MemoObservation, Nest, NestId,
    NestLocator, Phase, PierId, Placement, Qualification, State,
};
use crate::basis::{
    cell::{self, AdoptedUse, Rights, UseCandidate, UseConsumer, UseCursor, UseId},
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RegisteredUse, Registration},
};
use crate::utils::identity::treaty::Slot;
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
pub(crate) use admission::{
    ACTIVE_VIEW_PINS, ACTIVE_VIEW_TURNS, DeckViews, PROJECTION_PINS, PROJECTION_TURNS,
    UNIT_VIEW_LIMIT, ViewAdmission,
};
use core::ptr;
pub(super) use index::ViewIndex;
pub use index::ViewStorage;
use limen_treaty::model::NestRange;

pub use authority::ProtectRequest;
pub(crate) use authority::{RequesterAudience, ViewEdit};
pub(crate) use effect::EffectPosition;
pub(crate) use record::{Installation, View};
pub use record::{ViewId, ViewObservation, ViewPhase, ViewProgress};
use revision::{Protection, RevisionAccess};

/// The trusted address owner selects both endpoints. The receiving Context
/// must still join the original Context branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    pub(crate) mapping: MemoId,
    pub(crate) context: DeckId,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProjectRequest {
    pub fn context(self) -> DeckId {
        self.context
    }
}

pub(crate) type ProjectPosition = (MemoObservation, ViewId, Option<Registration>);

impl State {
    pub(crate) fn project_position(
        &mut self,
        request: ProjectRequest,
    ) -> Result<ProjectPosition, Error> {
        let context = request.context;
        if self.record(context.nest())?.phase != Phase::Living
            || self.deck_phase(context)? != Phase::Living
        {
            return Err(Error::Shut);
        }
        let mapping = self.address.mappings.original(request.mapping)?;
        let relation = mapping.relation();
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.mapping, context)?.is_some() {
            return Err(Error::Conflict);
        }
        self.allows_new_effect(relation.range)?;
        relation
            .placement
            .check(self, context.nest(), relation.range)?;
        let span = match relation.placement {
            Placement::Reserved(id) => self.address.spans.authorization(id)?,
            Placement::Standalone => None,
        };
        let id = self.projection_index.prepare(request.mapping, context)?;
        Ok((relation, id, span))
    }
}

impl Nest {
    pub fn prepare_project(
        &self,
        mapping: MemoId,
        context: DeckId,
        permit: HoldingAccess<DeckPermit>,
        rights: Rights,
    ) -> Result<ProjectRequest, Error> {
        if mapping.nest() != context.nest() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            mapping,
            context,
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
    ) -> Result<(Self, Option<RegisteredUse>), Error> {
        if custody.context() != id.context() {
            return Err(Error::Scope);
        }
        qualification.check_open(held)?;
        if !audience.matches_scope(id.context(), qualification.id()) {
            return Err(Error::Scope);
        }
        let allowed = input.check_prepared(held, audience).map_err(Error::Cell)?;
        if !allowed.matches_scope(id.context(), qualification.id()) {
            return Err(Error::Scope);
        }
        let span = span
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let context = permit
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let access = input
            .accept_after(
                held,
                id.consumer(),
                audience,
                &[span.as_ref(), context.as_ref()],
            )
            .map_err(Error::Cell)?;
        let span = span.map(|prepared| prepared.publish(held));
        let context = context.map(|prepared| prepared.publish(held));
        let (grant, span) = match context {
            Some(context) => (Some(context), span),
            None => (span, None),
        };
        // All fallible admission is complete. The native owner transfers its
        // original effect, not a mutable logical View.
        let installation = install(held);
        let mut projection = Self::installing(
            input.rights(),
            access,
            grant,
            EffectPosition {
                custody,
                local: effect,
                projection: id,
            },
            qualification,
        );
        if matches!(installation, Installation::Complete) {
            projection.activate();
        }
        Ok((projection, span))
    }
}

impl State {
    /// A cooperative Unit may enter either shared installation only while all
    /// original views are stable. Walk the paid Context list under the same Nest
    /// Turn as Unit publication/dispatch, without searching unrelated Mappings.
    pub(crate) fn check_shared_dispatch(&mut self, context: DeckId) -> Result<(), Error> {
        let mut cursor = self.deck_view(context)?;
        while let Some(id) = cursor {
            let view = self.projection_index.original(id)?;
            if view.projection.phase() != ViewPhase::Active
                || !self
                    .address
                    .mappings
                    .original(id.mapping())?
                    .admits_project()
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
        let mut view = self.refresh_view(id)?;
        if view.projection.current.revision != revision {
            return Err(Error::State);
        }
        view.remove();
        Ok(())
    }

    pub(crate) fn projection_requester(&mut self, id: ViewId) -> Result<PierId, Error> {
        self.refresh_view(id)?
            .projection
            .current
            .access
            .requester(id.context())
            .ok_or(Error::Gone)
    }

    /// Borrow the original view and propagate its Memo's explicit closure.
    /// This can enter Removing and update K; it is not a read-only lookup.
    pub(in crate::basis::nest) fn refresh_view(
        &mut self,
        id: ViewId,
    ) -> Result<ViewEdit<'_>, Error> {
        let mut view = self.original_view(id)?;
        if !view.memo_open() {
            view.remove();
        }
        Ok(view)
    }

    pub(super) fn original_view(&mut self, id: ViewId) -> Result<ViewEdit<'_>, Error> {
        let mapping = self.address.mappings.original(id.mapping())?;
        let (placement, range) = (mapping.placement, mapping.range);
        let projection = &mut self.projection_index.original_mut(id)?.projection;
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
            mapping,
            placement,
            range,
            projection,
        })
    }

    pub(crate) fn view_observation(&mut self, id: ViewId) -> Result<ViewObservation, Error> {
        self.record(id.mapping().nest())?;
        let view = self.refresh_view(id)?;
        Ok(view.projection.observation(view.placement, view.range))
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

impl Nest {
    /// Snapshot of the stored revision, accesses and last recorded phase.
    /// An ancestor can already be closed while discovery is pending. Even
    /// Active is only diagnostic: a native step checks the live gates with
    /// the Cell and the original Nest, and a Unit enters via its Seat.
    /// Observation also propagates an explicitly closed Memo to this view.
    pub fn observe_view(&self, id: ViewId) -> Result<ViewObservation, Error> {
        self.state.acquire(|state| state.view_observation(id))?
    }

    /// Return K (projections yet to enter Removing) and R (all unsettled projections)
    /// from one observation of the original address relation.
    pub fn memo_view_counts(&self, id: MemoId) -> Result<(usize, usize), Error> {
        self.state.acquire(|state| {
            state.record(id.nest())?;
            let mapping = state.address.mappings.original(id)?;
            Ok(mapping.views.counts())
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
            state.record(id.nest())?;
            let mapping = state.address.mappings.original(id)?;
            let Some(cursor) = after else {
                return Ok(mapping.projection_head);
            };
            if cursor.mapping() != id {
                return Err(Error::Scope);
            }
            Ok(state.projection_index.original(cursor)?.next)
        })?
    }

    /// Close this exact projection while its committed revision still matches.
    /// An accepted Protect keeps both accesses until native retirement completes.
    pub fn unproject(&self, id: ViewId, revision: u64) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.record(id.mapping().nest())?;
            state.close_revision(id, revision)
        })?
    }

    /// Join the address owner with the additional Context's Unproject holding
    /// to close the committed revision. Retirement survives the requester
    /// and keeps both sides of an in-flight protection until native withdrawal.
    pub fn unproject_authorized(
        &'static self,
        id: ViewId,
        revision: u64,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.mapping().nest());
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.record(binding.id())?;
            state.close_revision(id, revision)
        })?
    }
}

impl Nest {
    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Memo retirement as Unmap for the sole projection. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        &'static self,
        nest: NestId,
        cursor: &mut UseCursor,
        consumer: UseConsumer,
        access: UseId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if !ViewId::accepts_target(nest, consumer.0) {
            return Err(Error::Scope);
        }
        let binding = NestLocator::new(self, nest);
        let slot = cursor.slot();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell) = slot.together(held, binding.state());
            state.record(binding.id())?;
            if cursor
                .check_consumer(&mut cell, consumer, access)
                .map_err(Error::Cell)?
            {
                // A live original UseRecord with no matching Memo
                // is an invariant failure, not a Gone completion receipt.
                let projection = state
                    .view_target(binding.id(), consumer.0)
                    .ok_or(Error::Scope)?;
                let mut original = state.refresh_view(projection).map_err(|_| Error::State)?;
                let owns = |original: &AdoptedUse| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.projection.current.access)
                    && !original
                        .projection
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
            .projection
            .current
            .access
            .admits_requester(id.context(), source, reservation)
        {
            return Err(Error::Scope);
        }
        let mapping = self.address.mappings.original(id.mapping())?;
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        let mut next = mapping.projection_head;
        while let Some(id) = next {
            let view = self.projection_index.original(id)?;
            if view.projection.phase() != ViewPhase::Active {
                return Err(Error::Busy);
            }
            next = view.next;
        }
        Ok(range)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/lifecycle.rs"]
mod tests;
