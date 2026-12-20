//! Actual Internal leaf preparation, editing, synchronization and completion.
mod advance;
mod map;
mod recovery;

use self::recovery::Publish;
use super::Custody;
use metal::model::{InternalAddress, PhysicalRange};
use {
    crate::{
        basis::{
            hold::RecoveryWindow,
            mapping::{
                DeckId, DeckPermit, Error, Progress, ProjectRequest, ProtectCompletion, ProtectId,
                ProtectRequest, Qualification, RecoveryAttempt, RecoveryDecision, RecoveryInput,
                SpanId, ViewId, ViewPhase, ViewProgress,
                view::{EffectPosition, VIEW_PINS, VIEW_TURNS},
            },
            material::{
                self, Rights, grip,
                table::{CellPage, TableError},
            },
            pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
        },
        cross::custody::effect::{EffectStorage, Effects as BorrowedEffects},
        utils::{
            identity::treaty::Slot,
            sync::treaty::{TurnMode, TurnWorkspace},
        },
    },
    metal::memory::mmu::{
        internal::{PAGE_BYTES, Translation, TranslationPhase, Usage},
        treaty::{LeafAccess, Privilege},
    },
};

// One Nest, Qualification, Cell and grip::Palm. Both the access
// holding and any original Span registration can have a full chain.
const MAP_TURNS: usize = 4 + HOLDING_TURNS + CHAIN_TURNS;
const MAP_PINS: usize = 2 * HOLDING_PINS;
// A recovered first View and a new projection can also join one source
// window, one Deck holding and the independent request registration.
const RECOVERY_TURNS: usize = MAP_TURNS + RecoveryWindow::TURNS + HOLDING_TURNS + CHAIN_TURNS;
const RECOVERY_PINS: usize = MAP_PINS + RecoveryWindow::PINS + 2 * HOLDING_PINS;

pub type Effects<const N: usize> = EffectStorage<Translation<CellPage>, N>;

/// The permanent CPU owner also pays for the original private position.
/// Temporary device borrows use the same effect operations without it.
pub(crate) type Work = BorrowedEffects<'static, Translation<CellPage>, Option<Slot>>;

fn leaf(rights: Rights) -> Result<LeafAccess, material::Error> {
    match rights {
        Rights::READ => Ok(LeafAccess::ReadOnly),
        Rights::READ_WRITE => Ok(LeafAccess::ReadWrite),
        Rights::READ_EXECUTE => Ok(LeafAccess::ReadExecute),
        _ => Err(material::Error::Access),
    }
}

fn rights(access: LeafAccess) -> Rights {
    match access {
        LeafAccess::ReadOnly => Rights::READ,
        LeafAccess::ReadWrite => Rights::READ_WRITE,
        LeafAccess::ReadExecute => Rights::READ_EXECUTE,
    }
}

fn view_leaf(input: &grip::Hint) -> Result<LeafAccess, material::Error> {
    let physical = input.physical();
    if !physical.length().get().is_multiple_of(PAGE_BYTES) {
        return Err(material::Error::Access);
    }
    if !physical.start().get().is_multiple_of(PAGE_BYTES) {
        return Err(material::Error::Scope);
    }
    leaf(input.rights())
}

impl Custody<'static, 'static> {
    /// Supply the exact original writable View to a resident one-slot Unit
    /// pool. The native editor is exclusively retained for the rest of the
    /// runtime: no Protect, Unproject, reuse or root withdrawal is offered.
    /// End releases the continuation lease, not this permanent mapping.
    ///
    /// # Safety
    /// The platform dedicates the complete View exclusively to this stack
    /// pool, keeps its resident native environment available, and excludes
    /// conflicting physical access through any alias or independent grant.
    /// No peer can subsequently install this local root.
    pub unsafe fn supply_resident_stack(
        &'static mut self,
        view: ViewId,
        stacks: &mut crate::basis::unit::Stacks<1>,
        mode: TurnMode,
    ) -> Result<super::Binding, (&'static mut Self, Error)> {
        let range = match self.resident_stack_range(view, mode) {
            Ok(range) => range,
            Err(error) => return Err((self, error)),
        };
        if !unsafe { stacks.supply_mapping(0, view, range) } {
            return Err((self, Error::State));
        }
        Ok(self.execution_binding())
    }
}

impl Custody<'_, '_> {
    pub(crate) fn resident_stack_range(
        &self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<core::ops::Range<usize>, Error> {
        let root = &self.payload.root;
        let work = &self.payload.work;
        if id.deck() != self.deck() || root.installed().is_none() {
            return Err(Error::Scope);
        }
        if root.has_live_peer()
            || root.has_pending_edit()
            || work.has_preparation()
            || work.is_editing()
        {
            return Err(Error::Busy);
        }
        self.locator()
            .with_refreshed_view(id, self.qualification(), mode, |original, _| {
                if original.view().phase() != ViewPhase::Active
                    || original.view().rights() != Rights::READ_WRITE
                    || !original.stack_payload()
                {
                    return Err(Error::State);
                }
                let effect = work.retained(original.view().effect_position(id)?)?;
                if effect.phase() != TranslationPhase::Active
                    || crate::basis::nest::logical_range(effect.range()) != original.range()
                    || effect.access() != LeafAccess::ReadWrite
                    || effect.privilege() != Privilege::Kernel
                {
                    return Err(Error::State);
                }
                Ok(
                    usize::try_from(original.range().start().get()).map_err(|_| Error::Scope)?
                        ..usize::try_from(original.range().end().get())
                            .map_err(|_| Error::Scope)?,
                )
            })
    }
}

impl Editor<'_, '_, '_> {
    fn prepare_native(
        &mut self,
        address: InternalAddress,
        physical: PhysicalRange,
        access: LeafAccess,
        privilege: Privilege,
        mode: TurnMode,
    ) -> Result<Translation<CellPage>, TableError> {
        let prepare = match privilege {
            Privilege::Kernel => Usage::prepare_translation,
            Privilege::User => Usage::prepare_user_translation,
        };
        prepare(
            self.root,
            address,
            physical.start(),
            physical.length(),
            access,
            mode,
        )
    }
}

pub(crate) struct Editor<'a, 'control, 'scope> {
    pub(crate) binding: DeckId,
    pub(crate) qualification: &'static Qualification,
    pub(crate) root: &'a mut metal::memory::mmu::internal::Usage<'control, 'scope, CellPage>,
    pub(crate) work: &'a mut Work,
}

impl<'a, 'control, 'scope> Editor<'a, 'control, 'scope> {
    pub(crate) fn processor(
        binding: DeckId,
        qualification: &'static Qualification,
        root: &'a mut metal::memory::mmu::internal::Usage<'control, 'scope, CellPage>,
        work: &'a mut Work,
    ) -> Self {
        Self {
            binding,
            qualification,
            root,
            work,
        }
    }

    pub(crate) fn has_preparation(&self) -> bool {
        self.work.has_preparation()
    }

    pub(crate) fn editing_view(&self) -> Option<ViewId> {
        self.work.editing_view()
    }

    pub(crate) fn with_fault_usage<R>(
        &self,
        query: impl FnOnce(DeckId, &metal::memory::mmu::internal::Usage<'_, '_, CellPage>) -> R,
    ) -> R {
        query(self.binding, self.root)
    }
}

impl<'control, 'scope> Custody<'control, 'scope> {
    pub(crate) fn view_editor(&mut self) -> Editor<'_, 'control, 'scope> {
        Editor {
            binding: self.deck(),
            qualification: self.qualification(),
            root: &mut self.payload.root,
            work: &mut self.payload.work,
        }
    }
}

impl Custody<'_, '_> {
    /// Settle an unaccepted native preparation. It never wrote a leaf.
    pub fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        self.view_editor().cancel_preparation(mode)
    }
}

impl Custody<'_, '_> {
    /// Drive the actual native effect outside Nest/Cell Turns, then settle
    /// its original Memo. A Busy acknowledgement retains the work.
    ///
    /// # Safety
    /// All independent users of a removing or protecting mapping have
    /// stopped and cannot reenter the old revision. Retain the original
    /// local root, backing RAM and native control scope.
    pub unsafe fn advance_view(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        unsafe { self.view_editor().advance_view(id, mode) }
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        if self.work.has_preparation() {
            self.work.cancel(|translation| {
                assert!(matches!(
                    translation.phase(),
                    TranslationPhase::Prepared | TranslationPhase::Removing
                ));
                // At most four original, never-written leaves. A failed step
                // retains the exact remaining claims for a later cancellation.
                while translation.phase() != TranslationPhase::Removed {
                    unsafe { self.root.remove_translation(translation, mode) }
                        .map_err(Error::from)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

impl Custody<'_, '_> {
    /// Apply the same Project registration and native checks on the installed worker.
    ///
    /// # Safety
    /// The caller holds the live CPU root exclusively and preserves its execution
    /// and table-access paths for the entire native update.
    pub unsafe fn project(
        &mut self,
        request: ProjectRequest,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe { self.view_editor().project(request, receiver, access, mode) }
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn project(
        &mut self,
        request: ProjectRequest,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        self.check_project(request)?;
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        unsafe { self.project_checked(request, &input, None, mode) }
    }

    fn check_edit(&self, deck: DeckId) -> Result<(), Error> {
        if self.binding != deck {
            return Err(Error::Scope);
        }
        if self.work.has_preparation() || self.work.is_editing() || self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn check_project(&self, request: ProjectRequest) -> Result<(), Error> {
        self.root.installed().ok_or(Error::Scope)?;
        self.check_edit(request.deck())
    }

    // Discovery supplies the plan only. Adoption must still resolve the
    // original preparation and source under the complete publication Turn.
    unsafe fn project_checked(
        &mut self,
        request: ProjectRequest,
        input: &grip::Hint,
        publish: Option<&Publish>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let binding = self.binding;
        let qualification = self.qualification;
        let leaf = view_leaf(input).map_err(Error::Cell)?;
        let ((relation, _, span), custody) = binding.state().acquire(|state| {
            let position = state.project_position(request)?;
            let custody = state
                .custody_position(request.deck())?
                .ok_or(Error::Scope)?;
            Ok::<_, Error>((position, custody))
        })??;
        if input.rights() != request.rights
            || input.slice() != relation.target
            || !self
                .root
                .admits_span(super::range(relation.range), mode)
                .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let (recovery, privilege) = binding.state().acquire(|state| {
            let source = state.projection_source(relation.placement, request.deck())?;
            match (source, publish) {
                (Some((window, privilege)), Some(publish))
                    if relation.placement == Some(publish.span)
                        && request.permit == publish.permit
                        && privilege == publish.privilege =>
                {
                    Ok((Some(window), privilege))
                }
                (Some((window, Privilege::Kernel)), None) => Ok((Some(window), Privilege::Kernel)),
                (None, None) => Ok((None, Privilege::Kernel)),
                _ => Err(Error::Scope),
            }
        })??;
        let effect = self.work.free_effect()?;
        let physical = input.physical();
        let mut space = TurnWorkspace::<RECOVERY_TURNS>::new();
        let mut pins = [const { None }; RECOVERY_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        request.permit.plan(&mut plan).map_err(Error::Pend)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        // The Memo retains its Span and the Span its original source.
        // Joint publication rechecks that exact placement, permit and
        // request. Only the request's own registration remains to join.
        if let Some(window) = recovery {
            window.plan(&mut plan).map_err(Error::Flat)?;
        }
        if let Some(publish) = publish {
            publish
                .grant
                .plan_admission(&mut plan)
                .map_err(Error::Pend)?;
        }
        if let Some(span) = span {
            span.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        let translation = self
            .prepare_native(
                super::range(relation.range).start(),
                physical,
                leaf,
                privilege,
                mode,
            )
            .map_err(Error::Table)?;
        self.work.stage(effect, input.id(), translation);
        let result = plan
            .acquire(mode, |held| {
                let root = &*self.root;
                let work = &mut *self.work;
                let id = crate::cross::custody::view::publish_project(
                    binding,
                    request,
                    relation,
                    input,
                    qualification,
                    None,
                    span,
                    custody,
                    held,
                    |held| {
                        root.installed().ok_or(Error::Scope)?;
                        let translation = work.staged(input.id())?;
                        if crate::basis::nest::logical_range(translation.range()) != relation.range
                            || translation.physical() != physical
                            || translation.access() != leaf
                            || translation.privilege() != privilege
                            || translation.phase() != TranslationPhase::Prepared
                        {
                            return Err(Error::Scope);
                        }
                        if let Some(publish) = publish {
                            publish.validate(held, relation.range, input)?;
                        }
                        Ok(work)
                    },
                    |work, id, _| core::ops::ControlFlow::Break(work.accept(input.id(), id)),
                )?;
                if let Some(publish) = publish {
                    publish.record(held, id, 1);
                }
                Ok(id)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}

impl Custody<'_, '_> {
    /// Admit one complete change of the exact Active revision. Pure
    /// narrowing reuses its accepted access; widening must provide a new
    /// live preparation for all target rights on the same Cell and range.
    /// Failure preserves both the Active revision and original preparation.
    pub fn begin_protect(
        &mut self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static grip::Palm, grip::Id)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.view_editor()
            .begin_protect::<{ 3 + RecoveryWindow::TURNS + 3 * CHAIN_TURNS + HOLDING_TURNS }>(
                id,
                revision,
                rights,
                replacement,
                None,
                None,
                mode,
            )
    }

    /// Reserve a durable one-shot result in the same commit as both revisions.
    pub fn begin_protect_observed(
        &mut self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static grip::Palm, grip::Id)>,
        receiver: &'static ProtectCompletion,
        mode: TurnMode,
    ) -> Result<ProtectId, Error> {
        let revision =
            self.view_editor()
                .begin_protect::<{ 4 + RecoveryWindow::TURNS + 3 * CHAIN_TURNS + HOLDING_TURNS }>(
                    id,
                    revision,
                    rights,
                    replacement,
                    None,
                    Some(receiver),
                    mode,
                )?;
        Ok(ProtectId { view: id, revision })
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) fn protect_selected(
        &mut self,
        request: ProtectRequest,
        replacement: Option<(&'static grip::Palm, grip::Id)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.begin_protect::<{ 4 + RecoveryWindow::TURNS + 3 * CHAIN_TURNS + 2 * HOLDING_TURNS }>(
            request.id,
            request.revision,
            request.rights,
            replacement,
            Some(request.permit),
            request.completion,
            mode,
        )
    }

    fn begin_protect<const TURNS: usize>(
        &mut self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        replacement: Option<(&'static grip::Palm, grip::Id)>,
        operation: Option<HoldingAccess<DeckPermit>>,
        completion: Option<&'static ProtectCompletion>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.check_edit(id.deck())?;
        let (_, native) = self.root.installed().ok_or(Error::Scope)?;
        if !native.is_current() {
            return Err(Error::Scope);
        }
        let binding = self.binding;
        let qualification = self.qualification;
        let input = replacement
            .map(|(receiver, id)| {
                let input = receiver.discover_access(id)?;
                view_leaf(&input)?;
                Ok(input)
            })
            .transpose()
            .map_err(Error::Cell)?;
        let (ticket, custody, range, original_rights) = binding.state().acquire(|state| {
            state.protection_position(id, revision, qualification, rights, input.as_ref())
        })??;
        let leaf = leaf(rights).map_err(Error::Cell)?;
        let translation = self.work.retained(ticket)?;
        if crate::basis::nest::logical_range(translation.range()) != range {
            return Err(Error::Scope);
        }
        let native_rights = self::rights(translation.access());
        if native_rights != original_rights {
            return Err(Error::Cell(material::Error::Access));
        }
        let physical = translation.physical();
        let protection = translation.prepare_protection(leaf).map_err(Error::Table)?;
        binding.locator().protect::<TURNS>(
            ticket,
            revision,
            rights,
            input.as_ref(),
            operation,
            completion,
            qualification,
            custody,
            range,
            physical,
            native_rights,
            mode,
            || {
                self.work
                    .begin_edit(ticket)
                    .expect("preflighted original effect");
                self.work.editing_mut(ticket).begin_protection(protection);
            },
        )
    }
}

impl Editor<'_, '_, '_> {
    fn observe_recovery_memo(
        &self,
        id: ViewId,
        publish: &Publish,
        input: &grip::Hint,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let qualification = self.qualification;
        let binding = self.binding.locator();
        let memo = id.memo();
        let admission = binding.view_admission(id)?;
        let mut workspace = TurnWorkspace::<
            { 3 + VIEW_TURNS + RecoveryWindow::TURNS + 2 * HOLDING_TURNS + CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; VIEW_PINS + RecoveryWindow::PINS + 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        admission.plan(&mut plan)?;
        publish.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            let state = held.access(binding.state()).expect("original Nest");
            let target = input.slice();
            let range = state.recovery_memo_target(memo, publish.span, target)?;
            let audience = state.source_audience(self.binding, qualification, input.audience)?;
            input.check_prepared(held, audience).map_err(Error::Cell)?;
            publish.validate(held, range, input)?;
            self.root.installed().ok_or(Error::Scope)?;
            let revision =
                admission.with_refreshed_view(binding, held, qualification, |edit, _| {
                    let native = self.work.retained(edit.view().effect_position(id)?)?;
                    if edit.view().phase() != ViewPhase::Active
                        || !edit.view().rights().covers(input.rights())
                        || native.phase() != TranslationPhase::Active
                        || native.privilege() != publish.privilege
                    {
                        return Err(Error::Shut);
                    }
                    Ok(edit.view().revision())
                })?;
            publish.record(held, id, revision);
            Ok(id)
        })?
    }
}

impl Custody<'_, '_> {
    /// Commit a current Resident page under its original request. An exact
    /// replay reads the retained result even after the native mapping retires.
    ///
    /// # Safety
    /// Satisfy the original local translation and execution contract of Map.
    pub unsafe fn publish_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static grip::Palm,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe {
            self.view_editor()
                .publish_recovery(attempt, input, receiver, permit, mode)
        }
    }
}
impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn publish_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static grip::Palm,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let binding = self.binding;
        let (terms, decision, grant) = binding
            .state()
            .acquire(|s| s.recovery().request_snapshot(attempt))??;
        if terms.deck != binding {
            return Err(Error::Scope);
        }
        match decision {
            RecoveryDecision::Published {
                input: prior, view, ..
            } if prior == input => return Ok(view),
            RecoveryDecision::Published { .. } => return Err(Error::Conflict),
            RecoveryDecision::Cancelled => return Err(Error::Shut),
            RecoveryDecision::Waiting => {}
        }
        let (source, extent, privilege) = binding.state().acquire(|state| {
            let (source, extent, privilege) = state.checked_recovery_extent(terms)?;
            Ok::<_, Error>((source.source, extent, privilege))
        })??;
        let prepared = receiver
            .discover_access(input.access)
            .map_err(Error::Cell)?;
        let existing = binding
            .state()
            .acquire(|state| state.memo_at(binding.nest(), extent.range.start()))?;
        let work = Publish {
            binding,
            existing,
            source,
            attempt,
            span: terms.span,
            grant: grant.ok_or(Error::Shut)?,
            input,
            privilege,
            permit,
        };
        if let Some(existing) = existing {
            let view = binding
                .state()
                .acquire(|state| state.at_endpoints(existing, binding))??;
            if let Some(view) = view {
                return self.observe_recovery_memo(view, &work, &prepared, mode);
            }
            let project = ProjectRequest::new(existing, binding, permit, prepared.rights())?;
            self.check_project(project)?;
            return unsafe { self.project_checked(project, &prepared, Some(&work), mode) };
        }

        unsafe {
            self.map_checked::<RECOVERY_TURNS, RECOVERY_PINS>(
                map::Source::Recovery(&work),
                InternalAddress::new(extent.range.start().get()),
                &prepared,
                mode,
            )
        }
    }
}

impl Custody<'_, '_> {
    /// Resume the original shutdown after a revoke handoff or a lost hint.
    ///
    /// # Safety
    /// All independent users of this Span have stopped and cannot reenter
    /// the original revision. Retain the exclusive local translation scope.
    pub unsafe fn advance_revoked_span(
        &mut self,
        id: SpanId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        let memo = self
            .locator()
            .state()
            .acquire(|state| state.revoked_span_memo(self.id(), id))??;
        if let Some(memo) = memo {
            self.deck().owner().begin_unmap(memo)?;
            if let Some(id) = self
                .locator()
                .state()
                .acquire(|state| state.at_endpoints(memo, self.deck()))??
            {
                unsafe { self.advance_view(id, mode) }?;
            }
            return Ok(Progress::Pending);
        }
        self.finish_release_span(id)?;
        Ok(Progress::Retired)
    }
}
