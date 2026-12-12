//! Independent original roots keep their own offer and retirement duties.
use super::{
    Custody, Source,
    link::{Residence, SourceUse},
};
use {
    crate::{
        basis::{
            cell::table::CellPage,
            nest::{
                DeckId, DeckOperation, DeckPermit, DeckPublication, DeckRights, Error, Phase,
                Progress, Qualification,
            },
            pend::{BranchRevoker, HoldingAccess},
        },
        utils::{
            identity::treaty::Slot,
            sync::treaty::{TurnMode, TurnWorkspace},
        },
    },
    metal::memory::mmu::{
        internal::{QualifiedRoot, RootRetirement},
        table::TableProgress,
    },
};

pub struct OriginalRoot {
    phase: RootPhase,
    qualification: &'static Qualification,
}
enum RootPhase {
    Frozen(QualifiedRoot<CellPage>),
    Offered(SourceUse),
    Retiring(RootRetirement<CellPage>),
    Retired,
}
pub type RootCustody = super::super::Custody<OriginalRoot>;
impl Custody<'_, '_> {
    /// Publish a logical environment with no ordinary projections or processor
    /// associations. The trusted owner supplies a previously withdrawn or
    /// never-installed original tree. Rejection returns that same owner.
    pub fn create_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                DeckRights::new(&[DeckOperation::Inspect, DeckOperation::Shut])
                    .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Publish the original tree and the first management grant together,
    /// explicitly enabling delegation of fixed-local Unit admission.
    pub fn create_bindable_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                ])
                .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Opt in to independently delegated Unit and ordinary projection admission.
    pub fn create_projectable_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                    DeckOperation::Project,
                ])
                .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Also delegate changes to existing fixed-local projection revisions.
    pub fn create_editable_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                    DeckOperation::Project,
                    DeckOperation::Protect,
                ])
                .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Issue an explicit initial management grant for this new Context. It
    /// must carry Shut so the recipient can close admission. Narrower
    /// operation holdings can be derived after publication.
    pub fn create_managed_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        rights: DeckRights,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        if !rights.contains(DeckOperation::Shut) || rights.contains(DeckOperation::Associate) {
            return Err((root, Error::Scope));
        }
        let qualification = self.qualification();
        let locator = self.locator();
        let mut original = Some(root);
        let mut space = TurnWorkspace::<6>::new();
        let mut plan = space.plan();
        plan.insert(locator.state()).expect("Nest");
        if let Err(error) = qualification.plan(&mut plan) {
            return Err((original.take().unwrap(), error));
        }
        if let Err(error) = self.nest().plan_origin(&mut plan) {
            return Err((original.take().expect("original root"), error));
        }
        initial.plan(&mut plan);
        let result = plan
            .acquire(mode, |held| {
                qualification.check_open(held)?;
                let id = held
                    .access(locator.state())
                    .expect("Nest")
                    .prepare_context(locator.id())?;
                let (grant, revoker) =
                    initial.publish(self.nest(), held, DeckPermit { id, rights })?;
                let position = Slot::new(0).expect("one original root");
                held.access(locator.state())
                    .expect("Nest")
                    .publish_context(id, position);
                let custody = super::super::Custody::new(
                    locator,
                    id,
                    position,
                    OriginalRoot {
                        phase: RootPhase::Frozen(original.take().expect("original root")),
                        qualification,
                    },
                );
                Ok((custody, grant, revoker))
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        result.map_err(|error| (original.expect("rejected root"), error))
    }
}

impl RootCustody {
    pub fn offer(&mut self, processor: usize, source: &'static Source) -> Result<(), Error> {
        if !core::ptr::eq(source.qualification(), self.payload.qualification) {
            return Err(Error::Scope);
        }
        let locator = self.locator();
        let id = self.context();
        let position = self.position();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(locator.state()).expect("Nest");
        source.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            let original = source.prepare(held, id)?;
            let state = held.access(locator.state()).expect("Nest");
            self.check(state)?;
            if state.record(locator.id())?.phase != Phase::Living
                || state.deck_phase(id)? != Phase::Living
            {
                return Err(Error::Shut);
            }
            if !matches!(self.payload.phase, RootPhase::Frozen(_)) {
                return Err(Error::Busy);
            }
            let RootPhase::Frozen(tree) =
                core::mem::replace(&mut self.payload.phase, RootPhase::Offered(original))
            else {
                unreachable!()
            };
            original.publish(held);
            original.state(held)?.residence = Some(Residence::Offered { processor, tree });
            let _ = position;
            Ok(())
        })?
    }
    pub fn observe_use(&self) -> Result<Option<super::Use>, Error> {
        match self.payload.phase {
            RootPhase::Offered(source) => source.observe(),
            _ => Ok(None),
        }
    }

    /// Receive the same root after its original local use has returned.
    /// The Deck and its grants remain unchanged. A subsequent offer creates
    /// a new source association instead of reopening the returned one.
    pub fn collect_returned(&mut self) -> Result<(), Error> {
        let RootPhase::Offered(original) = self.payload.phase else {
            return Err(Error::State);
        };
        let locator = self.locator();
        let id = self.context();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(locator.state()).expect("Nest");
        original.source.plan(&mut plan)?;
        let root = plan.acquire(TurnMode::Fast, |held| {
            let state = held.access(locator.state()).expect("Nest");
            self.check(state)?;
            if state.deck_links(id)?.next().is_some() {
                return Err(Error::Busy);
            }
            let source = original.state(held)?;
            if !matches!(source.residence, Some(Residence::Returned(_))) {
                return Err(Error::Busy);
            }
            let Some(Residence::Returned(root)) = source.residence.take() else {
                unreachable!("original returned tree");
            };
            original.release(held);
            Ok(root)
        })??;
        self.payload.phase = RootPhase::Frozen(root);
        Ok(())
    }

    pub fn observe_deck(&self, id: DeckId) -> Result<super::super::RootObservation, Error> {
        if id != self.context() {
            return Err(Error::Scope);
        }
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        let locator = self.locator();
        plan.insert(locator.state()).expect("Nest");
        if let RootPhase::Offered(original) = self.payload.phase {
            original.source.plan(&mut plan)?;
        }
        plan.acquire(TurnMode::Fast, |held| {
            let state = held.access(locator.state()).expect("Nest");
            self.check(state)?;
            let phase = state.deck_phase(id)?;
            let root = match &self.payload.phase {
                RootPhase::Frozen(root) => Some(root.id()),
                RootPhase::Retiring(retirement) => retirement.root_id(),
                RootPhase::Retired => None,
                RootPhase::Offered(original) => match original.state(held)?.residence.as_ref() {
                    Some(Residence::Offered { tree, .. }) | Some(Residence::Returned(tree)) => {
                        Some(tree.id())
                    }
                    _ => return Err(Error::Busy),
                },
            };
            Ok(super::super::RootObservation { phase, root })
        })?
    }
    pub fn shut(&self) -> Result<(), Error> {
        self.locator().slot.close_deck(self.context())
    }
    pub fn advance_retirement(&mut self) -> Result<Progress, Error> {
        if matches!(self.payload.phase, RootPhase::Retired) {
            return Ok(Progress::Retired);
        }
        let locator = self.locator();
        let id = self.context();
        let position = self.position();
        if locator
            .state()
            .acquire(|state| state.begin_deck_retirement(id))??
            != Phase::Draining
        {
            return Ok(Progress::Pending);
        }
        match &mut self.payload.phase {
            RootPhase::Offered(original) => {
                let original = *original;
                let mut space = TurnWorkspace::<3>::new();
                let mut plan = space.plan();
                plan.insert(locator.state()).expect("Nest");
                original.source.plan(&mut plan)?;
                let returned = plan.acquire(TurnMode::Fast, |held| {
                    held.access(locator.state())
                        .expect("Nest")
                        .check_custody(id, position)?;
                    let residence = &mut original.state(held)?.residence;
                    if !matches!(
                        residence,
                        Some(Residence::Offered { .. } | Residence::Returned(_))
                    ) {
                        return Ok(None);
                    }
                    let tree = match residence.take().expect("original tree") {
                        Residence::Offered { tree, .. } | Residence::Returned(tree) => tree,
                        _ => unreachable!(),
                    };
                    original.release(held);
                    Ok::<_, Error>(Some(tree))
                })??;
                if let Some(root) = returned {
                    self.payload.phase = RootPhase::Frozen(root)
                }
                Ok(Progress::Pending)
            }
            RootPhase::Frozen(_) => {
                let RootPhase::Frozen(root) =
                    core::mem::replace(&mut self.payload.phase, RootPhase::Retired)
                else {
                    unreachable!()
                };
                match root.begin_retirement(TurnMode::Fast) {
                    Ok(retirement) => {
                        self.payload.phase = RootPhase::Retiring(retirement);
                        Ok(Progress::Pending)
                    }
                    Err((root, error)) => {
                        self.payload.phase = RootPhase::Frozen(root);
                        Err(Error::Table(error))
                    }
                }
            }
            RootPhase::Retiring(retirement) => {
                if retirement.advance(TurnMode::Fast).map_err(Error::Table)?
                    == TableProgress::Pending
                {
                    return Ok(Progress::Pending);
                }
                locator
                    .state()
                    .acquire(|state| state.finish_deck_custody(id, position))??;
                self.payload.phase = RootPhase::Retired;
                Ok(Progress::Retired)
            }
            RootPhase::Retired => Ok(Progress::Retired),
        }
    }
}

use crate::basis::nest::{SpanId, SpanPhase};
impl Custody<'_, '_> {
    pub fn finish_release_span(&mut self, id: SpanId) -> Result<(), Error> {
        if self.payload.work.has_preparation() || self.payload.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let has_source = self
            .locator()
            .state()
            .acquire(|state| Ok::<_, Error>(state.has_recovery_source(id)))??;
        if has_source {
            self.binding().settle_recovery_source(id, TurnMode::Slow)?;
        }
        let locator = self.locator();
        let authorization = locator
            .state()
            .acquire(|state| state.span_authorization(id))??;
        let mut space = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(locator.state()).expect("Nest");
        if let Some(original) = authorization {
            original.plan_retirement(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(TurnMode::Slow, |held| {
            let state = held.access(locator.state()).expect("Nest");
            state.check_span_release(id)?;
            if let Some(original) = authorization {
                original.unregister(held).map_err(Error::Pend)?;
            }
            held.access(locator.state()).expect("Nest").settle_span(id)
        })?
    }
    pub fn begin_delete(&mut self) -> Result<(), Error> {
        let locator = self.locator();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.execution_binding().plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            held.access(locator.state())
                .expect("Nest")
                .shut_nest(locator.id())?;
            if !self.payload.retired {
                self.payload.source.close_peers(held)?;
            }
            Ok(())
        })?
    }
    pub fn begin_drain(&mut self) -> Result<(), Error> {
        let locator = self.locator();
        locator.state().acquire(|state| {
            state.begin_drain(locator.id())?;
            if !self.payload.retired {
                state.close_deck(self.context())?;
            }
            Ok(())
        })?
    }
    /// End this exact Usage independently of every other native owner.
    ///
    /// # Safety
    /// End independent users and preserve the original restore path and table returns.
    pub unsafe fn advance_installed_context_retirement(
        &mut self,
        id: DeckId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        if id != self.context() {
            return Err(Error::Scope);
        }
        if self.payload.retired {
            return Ok(Progress::Retired);
        }
        let binding = self.binding();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.execution_binding().plan(&mut plan)?;
        let phase = plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("Nest");
            self.check(state)?;
            let phase = state.begin_deck_retirement(id)?;
            self.payload.source.close_peers(held)?;
            self.payload.source.reap(binding, held)?;
            Ok::<_, Error>(phase)
        })??;
        if phase != Phase::Draining {
            return Ok(Progress::Pending);
        }
        if self.payload.root.has_pending_supply() {
            unsafe { self.advance_supply(mode) }?;
            return Ok(Progress::Pending);
        }
        if self.payload.root.has_pending_prune() {
            unsafe { self.advance_prune(mode) }?;
            return Ok(Progress::Pending);
        }
        if self.payload.work.has_preparation() {
            self.cancel_preparation(mode)?;
            return Ok(Progress::Pending);
        }
        let view = binding.state().acquire(|state| state.deck_view(id))??;
        if let Some(view) = self.payload.work.editing_projection().or(view) {
            binding.state().acquire(|state| state.remove_view(view))??;
            unsafe { self.advance_projection(view, mode) }?;
            return Ok(Progress::Pending);
        }
        if unsafe { self.payload.root.advance_retirement(mode) }? == TableProgress::Pending {
            return Ok(Progress::Pending);
        }
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.execution_binding().plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.payload.source.reap(binding, held)?;
            let state = held.access(binding.state()).expect("Nest");
            self.check(state)?;
            if state.deck_has_units(id)?
                || state.deck_view(id)?.is_some()
                || state.view_count(id)? != 0
                || state.has_deck_exclusions(id)
                || state.deck_links(id)?.count() != 1
            {
                return Ok(Progress::Pending);
            }
            let source_slot = state.link_position(self.payload.source.id)?;
            state.detach_link(source_slot, self.payload.source.id);
            state
                .finish_deck_custody(id, self.position())
                .expect("closed exact native custody with no outstanding relationships");
            self.payload.source.release(held);
            self.payload.retired = true;
            Ok(Progress::Retired)
        })?
    }
    /// Advance this Usage and the Nest's bounded logical cleanup. Other native
    /// owners retain independent progress even after this one has returned.
    ///
    /// # Safety
    /// The original restore path and stopped-user obligations above apply.
    pub unsafe fn advance_retirement(&mut self) -> Result<Progress, Error> {
        let locator = self.locator();
        let work = locator.state().acquire(|state| {
            if self.payload.retired && matches!(state.record(locator.id()), Err(Error::Gone)) {
                return Ok(None);
            }
            state.retirement_work(locator.id()).map(Some)
        })??;
        let Some((mapping, span)) = work else {
            return Ok(Progress::Retired);
        };
        if !self.payload.retired {
            if self.payload.root.has_pending_supply() {
                unsafe { self.advance_supply(TurnMode::Slow) }?;
                return Ok(Progress::Pending);
            }
            if self.payload.root.has_pending_prune() {
                unsafe { self.advance_prune(TurnMode::Slow) }?;
                return Ok(Progress::Pending);
            }
            if self.payload.work.has_preparation() {
                self.cancel_preparation(TurnMode::Slow)?;
                return Ok(Progress::Pending);
            }
        }
        if let Some(mapping) = mapping {
            locator.slot.begin_unmap(mapping)?;
        }
        if let Some((span, phase)) = span {
            match phase {
                SpanPhase::Open => {
                    self.nest().begin_release_span(span)?;
                    return Ok(Progress::Pending);
                }
                SpanPhase::Shutting
                    if !self.payload.work.has_preparation() && !self.payload.work.is_editing() =>
                {
                    self.finish_release_span(span)?;
                    return Ok(Progress::Pending);
                }
                _ => (),
            }
        }
        if !self.payload.retired {
            unsafe { self.advance_installed_context_retirement(self.context(), TurnMode::Slow) }?;
        }
        locator.slot.advance_retirement(locator.id())
    }
}
