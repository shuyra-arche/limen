//! Native descriptor admission and retirement for independently retained device trees.
use super::{Custody, RequesterSlot};

use crate::{
    basis::{
        mapping::{
            CustodyPosition, DeckId, DeckPermit, Destination, Error, LinkId, MapPosition, MemoId,
            Native, NestId, PierId, ProjectRequest, Qualification, State, ViewId, ViewPhase,
            ViewProgress, view::ProjectPosition,
        },
        material::{Audience, Rights, grip, table::CellPage},
        pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    custody::effect::Vacancy,
    utils::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
use core::ops::ControlFlow;
use metal::memory::mmu::external::{
    table::LeafAccess,
    usage::{CheckedPage, Leaf, PreparedPage},
};
use {limen_treaty::model::NestAddress, metal::model::ExternalAddress};

/// The quiescent tree and the actual receiving slot remain exclusively
/// borrowed through descriptor publication. No persistent claim is needed.
struct Page<'a> {
    page: PreparedPage<'a, CellPage>,
    vacancy: Vacancy<'a, Option<Leaf>>,
    qualification: &'static Qualification,
    audience: Audience,
}

impl<'a, 'turn> Native<'turn> for Page<'a> {
    type Work = (CheckedPage<'a, 'turn, CellPage>, Vacancy<'a, Option<Leaf>>);

    fn qualification(&self, at: CustodyPosition) -> Result<&'static Qualification, Error> {
        if !self
            .audience
            .matches_scope(at.deck(), self.qualification.id())
        {
            return Err(Error::Scope);
        }
        Ok(self.qualification)
    }

    fn selection(&self) -> Option<Audience> {
        Some(self.audience)
    }

    fn check(
        self,
        held: &mut TurnAccess<'turn>,
        target: &Destination<'_>,
        _: &grip::Hint,
    ) -> Result<Self::Work, Error> {
        let range = self.page.range();
        if matches!(target, Destination::First(_) if !target.is_direct())
            || matches!(target, Destination::Existing(_, Some(_)))
            || range.start().get() != target.range().start().get()
            || range.length().get() != target.range().length().get()
        {
            return Err(Error::Scope);
        }
        let page = self.page.check(held).map_err(Error::Table)?;
        Ok((page, self.vacancy))
    }

    fn install(
        (page, vacancy): Self::Work,
        id: ViewId,
        held: &mut TurnAccess<'turn>,
    ) -> ControlFlow<Slot, Option<Slot>> {
        // The original idle tree excludes every walker. The same Turn
        // has just accepted the frame and all its continuous grants.
        let leaf = unsafe { page.publish(held) };
        ControlFlow::Continue(Some(vacancy.publish(id, Some(leaf))))
    }
}

fn effect_slot() -> Option<Slot> {
    Slot::new(0)
}

fn leaf_access(input: &grip::Hint) -> Result<LeafAccess, Error> {
    match input.rights() {
        Rights::READ => Ok(LeafAccess::Read),
        Rights::READ_WRITE => Ok(LeafAccess::ReadWrite),
        Rights::WRITE => Ok(LeafAccess::Write),
        _ => Err(Error::Scope),
    }
}

fn project_position<'a>(
    state: &mut State,
    request: &'a ProjectRequest,
) -> Result<ProjectPosition<'a>, Error> {
    let (position, _) = state.project_position(request)?;
    if state.has_recoverable_contents(position.relation().placement)? {
        return Err(Error::Scope);
    }
    Ok(position)
}

impl Custody {
    /// Project one page of an existing ordinary Memo. The closed physical
    /// audience and the Deck grant join the original Nest, target Cell,
    /// descriptor and any Span branch before publication. A subsequent
    /// projected bind independently checks all those gates and the source.
    pub fn project_qualified(
        &mut self,
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        qualification: &'static Qualification,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        self.project_audience(
            memo,
            deck,
            permit,
            qualification,
            Audience::qualified_sources(deck, qualification.id()),
            receiver,
            access,
            mode,
        )
    }

    /// Select one original physical isolation group.
    pub fn project(
        &mut self,
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        source.while_admitting(|| {
            self.project_audience(
                memo,
                deck,
                permit,
                source.qualification(),
                Audience::selected_source(deck, source.id()),
                receiver,
                access,
                mode,
            )
        })
    }

    /// The original prepaid association must stay current through publication.
    pub fn project_reserved(
        &mut self,
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        reservation: LinkId,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        if reservation.source() != source.id() || reservation.deck() != deck {
            return Err(Error::Scope);
        }
        source.while_reserved(reservation, || {
            self.project_audience(
                memo,
                deck,
                permit,
                source.qualification(),
                Audience::reserved_source(reservation),
                receiver,
                access,
                mode,
            )
        })
    }

    fn project_audience(
        &mut self,
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        qualification: &'static Qualification,
        audience: Audience,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let binding = self.locator();
        if memo.nest() != self.id() || deck.nest() != self.id() {
            return Err(Error::Scope);
        }
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        let native = leaf_access(&input)?;
        let request = ProjectRequest::new(memo, deck, permit, input.rights())?;
        let position = binding
            .state()
            .acquire(|state| project_position(state, &request))??;
        let relation = position.relation();
        let physical = input.physical();
        if input.slice() != relation.target
            || relation.range.length()
                != limen_treaty::model::ByteLength::new(physical.length().get())
        {
            return Err(Error::Scope);
        }
        if deck != self.deck() {
            return Err(Error::Scope);
        }
        let custody_position = self.custody_position();
        let material = &mut self.payload;
        let custody = &mut material.native;
        let work = &mut material.effects;
        if !custody.is_idle() {
            return Err(Error::Scope);
        }
        // Hold this exclusive borrow from the capacity check through
        // joint publication. No private claim survives this operation.
        let mut effects = work.borrow();
        let effect = effects.vacancy()?;
        // Exclusive idle custody excludes old uses, installations and table edits.
        let prepared = unsafe {
            custody.prepare_idle_page(
                ExternalAddress::new(relation.range.start().get()),
                physical,
                native,
                mode,
            )
        }
        .map_err(Error::Table)?;
        let mut workspace = TurnWorkspace::<{ 7 + 2 * HOLDING_TURNS + CHAIN_TURNS }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        permit.plan(&mut plan).map_err(Error::Pend)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        prepared.plan(&mut plan);
        position.plan_span(&mut plan)?;
        plan.acquire(mode, |held| {
            let page = Page {
                page: prepared,
                vacancy: effect,
                qualification,
                audience,
            };
            custody_position.project(&position, &input, None, page, held)
        })?
    }

    /// Inspect the closed physical audience for this original device view.
    pub fn view_pier(&self, id: ViewId) -> Result<PierId, Error> {
        if id.deck() != self.deck() {
            return Err(Error::Scope);
        }
        self.locator().state().acquire(|state| {
            self.check(state)?;
            state.view_pier(id)
        })?
    }

    /// Check continuous admission or remove the original offline descriptor
    /// and settle just its physical access. Partial retirement stays in the
    /// original Deck position until the final joint settlement succeeds.
    pub fn advance_view(&mut self, id: ViewId, mode: TurnMode) -> Result<ViewProgress, Error> {
        let binding = self.locator();
        if id.memo().nest() != self.id() {
            return Err(Error::Scope);
        }
        if id.deck() != self.deck() {
            return Err(Error::Scope);
        }
        let material = &mut self.payload;
        let custody = &mut material.native;
        let effects = &mut material.effects;
        if effects.original() != Some(id) {
            return Err(Error::Gone);
        }
        let bound = custody.binding().is_some();
        if !bound && !custody.is_idle() {
            return Err(Error::Scope);
        }
        // The same joint publication attached this leaf and admitted
        // the original qualification. Even after the source leaves, the
        // exact View retains the qualification through final settlement.
        let admission = binding.view_admission(id)?;
        let removal =
            admission.refresh(binding, admission.qualification(), mode, |edit, cell| {
                if edit.view().effect_slot() != effect_slot() {
                    return Err(Error::State);
                }
                let phase = edit.view().phase();
                if phase == ViewPhase::Active {
                    return Ok(ControlFlow::Break(ViewProgress::Active));
                }
                if bound {
                    return Ok(ControlFlow::Break(ViewProgress::Pending));
                }
                if phase != ViewPhase::Removing {
                    return Err(Error::State);
                }
                let ticket = edit.view().effect_position(id)?;
                let (physical, rights) = edit.initial_extent(id, cell)?;
                Ok(ControlFlow::Continue((
                    ticket,
                    edit.range(),
                    physical,
                    rights,
                )))
            })?;
        let (ticket @ (_, local), range, physical, rights) = match removal {
            ControlFlow::Break(progress) => return Ok(progress),
            ControlFlow::Continue(terms) => terms,
        };
        let mut storage = effects.borrow();
        storage.begin_edit(ticket)?;
        let original = storage.editing_mut(ticket);
        // None inside this occupied position records an actual successful
        // unmap. A Busy logical settlement must never repeat that effect.
        if let Some(leaf) = original.as_ref() {
            let native = leaf.range();
            if native.start().get() != range.start().get()
                || native.length().get() != range.length().get()
            {
                return Err(Error::State);
            }
        }
        if let Some(leaf) = original.take()
            && let Err((leaf, error)) = unsafe { custody.unmap_idle_page(leaf, mode) }
        {
            *original = Some(leaf);
            return Err(Error::Table(error));
        }
        let result = binding.settle_view(id, range, Some(local), physical, rights, mode)?;
        storage.settle(ticket);
        Ok(result)
    }
}

impl Custody {
    /// Publish an ordinary address relation and its first native device leaf
    /// together. The stopped source retains its original reservation. Binding
    /// that source is a later operation with its own continuous authorization.
    pub fn map_reserved(
        &mut self,
        management: HoldingAccess<NestId>,
        permit: HoldingAccess<DeckPermit>,
        source: &'static RequesterSlot,
        reservation: LinkId,
        address: ExternalAddress,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let binding = self.locator();
        let deck = reservation.deck();
        if deck.nest() != binding.id() || reservation.source() != source.id() {
            return Err(Error::Scope);
        }
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        let physical = input.physical();
        let native = leaf_access(&input)?;
        if deck != self.deck() {
            return Err(Error::Scope);
        }
        let custody_position = self.custody_position();
        let material = &mut self.payload;
        let custody = &mut material.native;
        let work = &mut material.effects;
        if !custody.is_idle() || work.original().is_some() {
            return Err(Error::Busy);
        }
        let mut effects = work.borrow();
        let effect = effects.vacancy()?;
        source.while_reserved(reservation, || {
            // Source quiescence and the idle original tree exclude any native walker.
            let prepared = unsafe { custody.prepare_idle_page(address, physical, native, mode) }
                .map_err(Error::Table)?;
            let native_range = prepared.range();
            let range = NestAddress::new(native_range.start().get())
                .range(limen_treaty::model::ByteLength::new(
                    native_range.length().get(),
                ))
                .expect("checked device interval");
            let mut space = TurnWorkspace::<{ 7 + 3 * HOLDING_TURNS }>::new();
            let mut pins = [const { None }; 3 * HOLDING_PINS];
            let mut plan = space.plan_with_pins(&mut pins);
            plan.insert(binding.state()).expect("original Nest");
            source.qualification().plan(&mut plan)?;
            management.plan(&mut plan).map_err(Error::Pend)?;
            permit.plan(&mut plan).map_err(Error::Pend)?;
            input.plan_access(&mut plan).map_err(Error::Cell)?;
            prepared.plan(&mut plan);
            plan.acquire(mode, |held| {
                source.qualification().check_open(held)?;
                management.check_management(held, deck.nest())?;
                let page = Page {
                    page: prepared,
                    vacancy: effect,
                    qualification: source.qualification(),
                    audience: Audience::reserved_source(reservation),
                };
                custody_position.map(&MapPosition::direct(range, &permit), &input, page, held)
            })?
        })
    }
}
