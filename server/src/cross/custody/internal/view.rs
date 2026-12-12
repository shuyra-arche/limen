//! Actual Internal leaf preparation, editing, synchronization and completion.
use super::Custody;
use {
    crate::{
        basis::{
            cell::{
                self, Rights, UseCandidate, UseId, UseReceiver,
                table::{CellPage, TableError},
            },
            flat::BoundSource,
            nest::{
                CustodyPosition, DeckLocator, DeckPermit, Error, MemoSource, Placement, Progress,
                ProjectRequest, ProtectCompletion, ProtectId, ProtectRequest, Qualification,
                RecoveryAttempt, RecoveryDecision, RecoveryInput, SpanId, ViewId, ViewPhase,
                ViewProgress,
                view::{Installation, PROJECTION_PINS, PROJECTION_TURNS, View},
            },
            pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
        },
        cross::custody::{
            effect::{
                EffectLease, EffectStorage, EffectTicket, Effects as BorrowedEffects,
                PreparedEffect,
            },
            recovery::Publish,
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::memory::mmu::{
        internal::{PAGE_BYTES, Translation, TranslationPhase, Usage},
        treaty::{LeafAccess, Privilege},
    },
};
use {
    limen_treaty::model::NestRange,
    metal::model::{InternalAddress, PhysicalRange},
};

pub type Effects<const N: usize> = EffectStorage<Translation<CellPage>, N>;
struct Preparation {
    reservation: PreparedEffect,
    native: Translation<CellPage>,
}

struct ActiveWork {
    lease: EffectLease<Translation<CellPage>>,
}

impl ActiveWork {
    fn id(&self) -> ViewId {
        self.lease.ticket().projection
    }
    fn ticket(&self) -> EffectTicket {
        self.lease.ticket()
    }
}

/// The exact native owner retains failed preparations and every in-flight edit.
/// The prepaid storage retains its edit position between individual polls.
pub(crate) struct Work {
    effects: BorrowedEffects<'static, Translation<CellPage>>,
    prepared: Option<Preparation>,
    active: Option<ActiveWork>,
    failed_install: bool,
}

impl Work {
    pub(crate) fn with_effects<const E: usize>(effects: &'static mut Effects<E>) -> Self {
        Self {
            effects: effects.borrow(),
            prepared: None,
            active: None,
            failed_install: false,
        }
    }

    pub(crate) fn has_preparation(&self) -> bool {
        self.prepared.is_some()
    }
    pub(crate) fn is_editing(&self) -> bool {
        self.effects.editing().is_some()
    }
    pub(crate) fn editing_projection(&self) -> Option<ViewId> {
        self.effects.editing().map(|ticket| ticket.projection)
    }

    fn free_effect(&self) -> Result<crate::utils::identity::treaty::Slot, Error> {
        if let Some(prepared) = &self.prepared {
            return Ok(prepared.reservation.slot());
        }
        self.effects.vacant()
    }

    fn reserve(&mut self, request: crate::basis::pend::UseTarget) -> Result<PreparedEffect, Error> {
        if self.has_preparation() || self.is_editing() {
            return Err(Error::Busy);
        }
        self.effects.prepare(request)
    }

    fn cancel_reservation(&mut self, prepared: PreparedEffect) {
        self.effects.cancel(prepared);
    }

    fn prepare(&mut self, reservation: PreparedEffect, native: Translation<CellPage>) {
        assert!(
            self.prepared
                .replace(Preparation {
                    reservation,
                    native
                })
                .is_none()
        );
    }

    fn cancelled(&mut self) {
        let preparation = self.prepared.take().expect("original preparation");
        assert_eq!(preparation.native.phase(), TranslationPhase::Removed);
        self.effects.cancel(preparation.reservation);
    }

    fn publish_effect(&mut self, slot: crate::utils::identity::treaty::Slot, id: ViewId) {
        let preparation = self.prepared.take().expect("original leaf preparation");
        assert_eq!(preparation.reservation.slot(), slot);
        self.effects
            .publish(preparation.reservation, id, preparation.native);
    }

    fn effect(&self, ticket: EffectTicket) -> Result<&Translation<CellPage>, Error> {
        self.effects.retained(ticket)
    }

    fn lease(&mut self, ticket: EffectTicket) -> Result<(), Error> {
        if let Some(active) = &self.active {
            return if active.ticket() == ticket {
                Ok(())
            } else {
                Err(Error::Busy)
            };
        }
        self.active = Some(ActiveWork {
            lease: self.effects.lease(ticket)?,
        });
        Ok(())
    }

    fn editing(&self, ticket: EffectTicket) -> &Translation<CellPage> {
        let active = self.active.as_ref().expect("original leased effect");
        assert_eq!(active.ticket(), ticket);
        active.lease.native()
    }

    fn editing_mut(&mut self, ticket: EffectTicket) -> &mut Translation<CellPage> {
        let active = self.active.as_mut().expect("original leased effect");
        assert_eq!(active.ticket(), ticket);
        active.lease.native_mut()
    }

    fn return_pending(&mut self) {
        if let Some(active) = self.active.take() {
            self.effects.return_lease(active.lease);
        }
    }

    fn complete(&mut self) {
        let active = self.active.take().expect("original leased effect");
        let ticket = active.ticket();
        self.effects.return_lease(active.lease);
        self.effects.complete_edit(ticket);
        self.failed_install = false;
    }

    fn settle(&mut self) {
        let active = self.active.take().expect("original leased effect");
        self.effects.settle(active.lease);
        self.failed_install = false;
    }
}

fn effect_ticket(projection: &View, id: ViewId) -> Result<EffectTicket, Error> {
    Ok(EffectTicket {
        slot: projection.effect_slot().ok_or(Error::Scope)?,
        projection: id,
    })
}

fn leaf(rights: Rights) -> Result<LeafAccess, cell::Error> {
    match rights {
        Rights::READ => Ok(LeafAccess::ReadOnly),
        Rights::READ_WRITE => Ok(LeafAccess::ReadWrite),
        Rights::READ_EXECUTE => Ok(LeafAccess::ReadExecute),
        _ => Err(cell::Error::Access),
    }
}

fn rights(access: LeafAccess) -> Rights {
    match access {
        LeafAccess::ReadOnly => Rights::READ,
        LeafAccess::ReadWrite => Rights::READ_WRITE,
        LeafAccess::ReadExecute => Rights::READ_EXECUTE,
    }
}

pub(super) fn projection_input(
    receiver: &'static UseReceiver,
    access: UseId,
) -> Result<(UseCandidate, LeafAccess), cell::Error> {
    projection_leaf(receiver.discover_access(access)?)
}

fn projection_leaf(input: UseCandidate) -> Result<(UseCandidate, LeafAccess), cell::Error> {
    let physical = input.physical();
    if !physical.length().get().is_multiple_of(PAGE_BYTES) {
        return Err(cell::Error::Access);
    }
    if !physical.start().get().is_multiple_of(PAGE_BYTES) {
        return Err(cell::Error::Scope);
    }
    let leaf = leaf(input.rights())?;
    Ok((input, leaf))
}

impl Custody<'_, '_> {
    /// Consume a Prepared access only if the selected placement, Cell authority,
    /// Mapping slot and retained native leaf can jointly admit it.
    /// Failure leaves the original preparation in its original receiver.
    ///
    /// # Safety
    /// The original source's mapped RAM has compatible Normal attributes.
    /// The target interval is not required for the root's execution/stack
    /// or table access continuity; this is the admitted exclusive local
    /// Processor scope, not a remote or device translation.
    pub unsafe fn map(
        &mut self,
        placement: impl Into<Placement>,
        address: InternalAddress,
        receiver: &'static UseReceiver,
        access: UseId,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe {
            self.map_checked::<{ 5 + CHAIN_TURNS + HOLDING_TURNS }, { 2 * HOLDING_PINS }>(
                placement.into(),
                address,
                receiver,
                access,
                None,
                mode,
            )
        }
    }

    pub(crate) unsafe fn map_checked<const TURNS: usize, const PINS: usize>(
        &mut self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static UseReceiver,
        access: UseId,
        source: Option<&dyn MemoSource>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe {
            self.projection_editor()
                .map_checked::<TURNS, PINS>(placement, address, receiver, access, source, mode)
        }
    }
}

#[cfg(limen_target)]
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
        if !unsafe { stacks.supply_mapping(view, range) } {
            return Err((self, Error::State));
        }
        Ok(self.execution_binding())
    }

    fn resident_stack_range(
        &self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<core::ops::Range<usize>, Error> {
        let root = &self.payload.root;
        let work = &self.payload.work;
        if id.context() != self.context() || root.installed().is_none() {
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
                if original.projection().phase() != ViewPhase::Active
                    || original.projection().rights() != Rights::READ_WRITE
                    || !matches!(original.placement, Placement::Reserved(_))
                {
                    return Err(Error::State);
                }
                let effect = work.effect(effect_ticket(original.projection(), id)?)?;
                if effect.phase() != TranslationPhase::Active
                    || crate::basis::nest::logical_range(effect.range()) != original.range
                    || effect.access() != LeafAccess::ReadWrite
                {
                    return Err(Error::State);
                }
                Ok(
                    usize::try_from(original.range.start().get()).map_err(|_| Error::Scope)?
                        ..usize::try_from(original.range.end().get()).map_err(|_| Error::Scope)?,
                )
            })
    }
}

/// The Cell preparation, selected logical range and original Span grant discovered
/// before taking the joint Turn. Publication revalidates all three under protection.
pub(crate) struct MapInput {
    placement: Placement,
    range: NestRange,
    access: cell::UseCandidate,
    leaf: metal::memory::mmu::treaty::LeafAccess,
    privilege: Privilege,
    authorization: Option<crate::basis::pend::Registration>,
    qualification: &'static Qualification,
    custody: CustodyPosition,
    request: crate::basis::pend::UseTarget,
}

impl Editor<'_, '_, '_> {
    pub(crate) fn map_input(
        &self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static UseReceiver,
        access: UseId,
        recovery: Option<Privilege>,
        mode: TurnMode,
    ) -> Result<MapInput, Error> {
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        let (input, leaf) = projection_leaf(input).map_err(Error::Cell)?;
        let physical = input.physical();
        let range: limen_treaty::model::NestRange = crate::basis::nest::logical_range(
            address.range(physical.length()).ok_or(Error::Scope)?,
        );
        let binding = self.binding;
        let qualification = self.qualification;
        let (authorization, custody) = binding.state().acquire(|state| {
            state.memo_position(binding.context(), placement, range, recovery.is_some())?;
            // Existing address ownership keeps its Conflict result. A distinct
            // address cannot enter this custody's unfinished native wave.
            if self.work.has_preparation() || self.work.is_editing() {
                return Err(Error::Busy);
            }
            state.prepare_memo(binding.context())?;
            let authorization = match placement {
                Placement::Reserved(span) => state.span_authorization(span)?,
                Placement::Standalone => None,
            };
            let custody = state
                .custody_position(binding.context())?
                .ok_or(Error::Scope)?;
            Ok::<_, Error>((authorization, custody))
        })??;
        if self.root.has_pending_edit() {
            return Err(Error::Table(TableError::State));
        }
        if !self
            .root
            .admits_span(super::range(range), mode)
            .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        self.work.free_effect()?;
        Ok(MapInput {
            placement,
            range,
            access: input,
            leaf,
            privilege: recovery.unwrap_or(Privilege::Kernel),
            authorization,
            qualification,
            custody,
            request: access.consumer::<Preparation>().0,
        })
    }

    pub(crate) fn stage_map<'a>(
        &mut self,
        input: &'a MapInput,
        source: Option<&dyn MemoSource>,
        plan: &mut TurnPlan<'a, '_>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        plan.insert(self.binding.state()).expect("original Nest");
        input.qualification.plan(plan)?;
        input.access.plan_access(plan).map_err(Error::Cell)?;
        if let Some(source) = source {
            source.plan(plan)?;
        }
        if let Some(grant) = input.authorization {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        let physical = input.access.physical();
        let address = super::range(input.range).start();
        let reservation = self.work.reserve(input.request)?;
        let translation = self
            .prepare_native(address, physical, input.leaf, input.privilege, mode)
            .map_err(Error::Table);
        match translation {
            Ok(translation) => self.work.prepare(reservation, translation),
            Err(error) => {
                self.work.cancel_reservation(reservation);
                return Err(error);
            }
        }
        Ok(())
    }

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

    pub(crate) fn publish_map(
        &mut self,
        held: &mut TurnAccess<'_>,
        candidate: &MapInput,
        source: Option<&dyn MemoSource>,
        context_permit: Option<crate::basis::pend::HoldingAccess<DeckPermit>>,
    ) -> Result<ViewId, Error> {
        let binding = self.binding;
        let input = &candidate.access;
        let effect = self.work.free_effect()?;
        let root = &*self.root;
        let work = &mut *self.work;
        crate::cross::custody::view::publish_map(
            binding,
            candidate.placement,
            candidate.range,
            input,
            candidate.qualification,
            None,
            context_permit,
            candidate.authorization,
            candidate.custody,
            Some(effect),
            context_permit.is_some(),
            held,
            |held| {
                root.installed().ok_or(Error::Scope)?;
                if let Some(source) = source {
                    let Placement::Reserved(span) = candidate.placement else {
                        return Err(Error::Scope);
                    };
                    let interval = held
                        .access(binding.state())
                        .expect("original Nest")
                        .span_observation(span)?
                        .range;
                    source.validate(held, interval, candidate.range, input.region())?;
                }
                let translation = &work
                    .prepared
                    .as_ref()
                    .expect("original leaf preparation")
                    .native;
                if translation.phase() != TranslationPhase::Prepared
                    || translation.physical() != input.physical()
                    || crate::basis::nest::logical_range(translation.range()) != candidate.range
                    || translation.access() != candidate.leaf
                    || translation.privilege() != candidate.privilege
                {
                    return Err(Error::Cell(cell::Error::Scope));
                }
                Ok(work)
            },
            |work, id, _| {
                work.publish_effect(effect, id);
                Installation::Pending
            },
        )
    }

    pub(crate) unsafe fn map_checked<const TURNS: usize, const PINS: usize>(
        &mut self,
        placement: Placement,
        address: InternalAddress,
        receiver: &'static UseReceiver,
        access: UseId,
        source: Option<&dyn MemoSource>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let candidate = self.map_input(placement, address, receiver, access, None, mode)?;
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { None }; PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.stage_map(&candidate, source, &mut plan, mode)?;
        let result = plan
            .acquire(mode, |held| {
                self.publish_map(held, &candidate, source, None)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}

pub(crate) struct Editor<'a, 'control, 'scope> {
    pub(crate) binding: DeckLocator,
    pub(crate) qualification: &'static Qualification,
    pub(crate) root: &'a mut metal::memory::mmu::internal::Usage<'control, 'scope, CellPage>,
    pub(crate) work: &'a mut Work,
}

impl<'a, 'control, 'scope> Editor<'a, 'control, 'scope> {
    pub(crate) fn processor(
        binding: DeckLocator,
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
        self.work.prepared.is_some()
    }

    pub(crate) fn editing_projection(&self) -> Option<ViewId> {
        self.work.editing_projection()
    }

    pub(crate) fn with_fault_usage<R>(
        &self,
        query: impl FnOnce(DeckLocator, &metal::memory::mmu::internal::Usage<'_, '_, CellPage>) -> R,
    ) -> R {
        query(self.binding, self.root)
    }
}

impl<'control, 'scope> Custody<'control, 'scope> {
    pub(crate) fn projection_editor(&mut self) -> Editor<'_, 'control, 'scope> {
        Editor {
            binding: self.binding(),
            qualification: self.qualification(),
            root: &mut self.payload.root,
            work: &mut self.payload.work,
        }
    }
}

impl Custody<'_, '_> {
    /// Settle an unaccepted native preparation. It never wrote a leaf.
    pub fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        self.projection_editor().cancel_preparation(mode)
    }
}

impl Custody<'_, '_> {
    /// Drive the actual native effect outside Nest/Cell Turns, then settle
    /// its original Mapping. A Busy acknowledgement retains the work.
    ///
    /// # Safety
    /// All independent users of a removing or protecting mapping have
    /// stopped and cannot reenter the old revision. Retain the original
    /// local root, backing RAM and native control scope.
    pub unsafe fn advance_projection(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        unsafe { self.projection_editor().advance_projection(id, mode) }
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        if let Some(preparation) = self.work.prepared.as_mut() {
            let translation = &mut preparation.native;
            assert!(matches!(
                translation.phase(),
                TranslationPhase::Prepared | TranslationPhase::Removing
            ));
            // At most four original, never-written leaves. A failed step
            // retains the exact remaining claims for a later cancellation.
            while translation.phase() != TranslationPhase::Removed {
                unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
            }
            self.work.cancelled();
        }
        Ok(())
    }
    pub(crate) unsafe fn advance_projection(
        &mut self,
        id: ViewId,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        let result = unsafe { self.advance_step(id, mode) };
        self.work.return_pending();
        result
    }

    unsafe fn advance_step(&mut self, id: ViewId, mode: TurnMode) -> Result<ViewProgress, Error> {
        if id.context() != self.binding.context() || self.root.installed().is_none() {
            return Err(Error::Scope);
        }

        if self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let binding = self.binding;
        if self
            .work
            .editing_projection()
            .is_some_and(|original| original != id)
        {
            return Err(Error::Busy);
        }
        let qualification = self.qualification;
        let nest = binding.locator();
        let phase = nest.with_refreshed_view(id, qualification, mode, |mut original, _| {
            if self.work.failed_install {
                original.remove();
            }
            if original.projection().phase() == ViewPhase::Active {
                let effect = self
                    .work
                    .effect(effect_ticket(original.projection(), id)?)?;
                if effect.phase() != TranslationPhase::Active
                    || crate::basis::nest::logical_range(effect.range()) != original.range
                    || rights(effect.access()) != original.projection().rights()
                {
                    return Err(Error::State);
                }
                if self.root.installed().is_none() {
                    return Err(Error::Scope);
                }
                return Ok(ViewPhase::Active);
            }
            self.work.lease(effect_ticket(original.projection(), id)?)?;
            Ok(original.projection().phase())
        })?;
        if phase == ViewPhase::Active {
            return Ok(ViewProgress::Active);
        }
        let ticket = self
            .work
            .active
            .as_ref()
            .expect("original native work")
            .ticket();
        let translation = self.work.editing_mut(ticket);
        if phase == ViewPhase::Installing {
            if let Err(error) = unsafe { self.root.install_translation(translation, mode) } {
                let error = Error::from(error);
                if error
                    != Error::Table(TableError::Acquire(
                        metal::memory::mmu::treaty::AcquireError::Busy,
                    ))
                {
                    self.work.failed_install = true;
                }
                return Err(error);
            }
            if translation.phase() != TranslationPhase::Active {
                return Ok(ViewProgress::Pending);
            }
            return nest.with_refreshed_view(id, qualification, mode, |mut original, _| {
                if effect_ticket(original.projection(), id)?
                    != self
                        .work
                        .active
                        .as_ref()
                        .expect("original installation")
                        .ticket()
                {
                    return Err(Error::State);
                }
                if original.projection().phase() == ViewPhase::Installing {
                    self.work.complete();
                    original.activate();
                    Ok(ViewProgress::Active)
                } else {
                    Ok(ViewProgress::Pending)
                }
            });
        }

        if phase == ViewPhase::Protecting {
            if let Err(error) = unsafe { self.root.advance_protection(translation, mode) } {
                let error = Error::from(error);
                if error
                    != Error::Table(TableError::Acquire(
                        metal::memory::mmu::treaty::AcquireError::Busy,
                    ))
                {
                    self.work.failed_install = true;
                }
                return Err(error);
            }
            if translation.phase() != TranslationPhase::Active {
                return Ok(ViewProgress::Pending);
            }
            let work = &mut *self.work;
            return nest.finish_protect(id, qualification, mode, move |original| {
                let translation = work.editing(ticket);
                if effect_ticket(original.projection(), id)? != ticket
                    || original.range != crate::basis::nest::logical_range(translation.range())
                {
                    return Err(Error::State);
                }
                if translation.phase() != TranslationPhase::Active {
                    return Err(Error::Cell(cell::Error::Access));
                }
                let physical = translation.physical();
                let rights = rights(translation.access());
                Ok((physical, rights, move || work.complete()))
            });
        }

        unsafe { self.root.remove_translation(translation, mode) }.map_err(Error::from)?;
        if translation.phase() != TranslationPhase::Removed {
            return Ok(ViewProgress::Pending);
        }
        self.settle_projection(id, mode)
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
        receiver: &'static UseReceiver,
        access: UseId,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe {
            self.projection_editor()
                .project(request, receiver, access, mode)
        }
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn project(
        &mut self,
        request: ProjectRequest,
        receiver: &'static UseReceiver,
        access: UseId,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe { self.project_checked(request, receiver, access, None, mode) }
    }
    pub(crate) unsafe fn project_checked(
        &mut self,
        request: ProjectRequest,
        receiver: &'static UseReceiver,
        access: UseId,
        publish: Option<&crate::cross::custody::recovery::Publish>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        if self.binding.context() != request.context || self.root.installed().is_none() {
            return Err(Error::Scope);
        }
        if self.work.has_preparation() || self.work.is_editing() || self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let binding = self.binding;
        let qualification = self.qualification;
        let (input, leaf) = projection_input(receiver, access).map_err(Error::Cell)?;
        let ((relation, _, span), custody) = binding.state().acquire(|state| {
            let position = state.project_position(request)?;
            let custody = state
                .custody_position(request.context)?
                .ok_or(Error::Scope)?;
            Ok::<_, Error>((position, custody))
        })??;
        if input.rights() != request.rights
            || input.region() != relation.target
            || !self
                .root
                .admits_span(super::range(relation.range), mode)
                .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let recovery = binding
            .state()
            .acquire(|s| s.placement_source(relation.placement))??;
        let privilege = match (recovery, publish) {
            (Some(source), Some(publish))
                if source.privilege(request.context)? == publish.privilege =>
            {
                publish.privilege
            }
            (Some(source), None) if source.privilege(request.context)? == Privilege::Kernel => {
                Privilege::Kernel
            }
            (None, None) => Privilege::Kernel,
            _ => return Err(Error::Scope),
        };
        let effect = self.work.free_effect()?;
        let physical = input.physical();
        let mut space = TurnWorkspace::<
            { 4 + 2 * BoundSource::TURNS + 3 * HOLDING_TURNS + 2 * CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; 2 * BoundSource::PINS + 5 * HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        request.permit.plan(&mut plan).map_err(Error::Pend)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        if let Some(publish) = publish {
            MemoSource::plan(publish, &mut plan)?;
        }
        if let Some(r) = recovery {
            r.source.plan(&mut plan).map_err(Error::Flat)?;
        }
        if let Some(span) = span {
            span.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        let reservation = self.work.reserve(access.consumer::<Preparation>().0)?;
        let translation = self
            .prepare_native(
                super::range(relation.range).start(),
                physical,
                leaf,
                privilege,
                mode,
            )
            .map_err(Error::Table);
        match translation {
            Ok(translation) => self.work.prepare(reservation, translation),
            Err(error) => {
                self.work.cancel_reservation(reservation);
                return Err(error);
            }
        }
        let result = plan
            .acquire(mode, |held| {
                let root = &*self.root;
                let work = &mut *self.work;
                let id = crate::cross::custody::view::publish_project(
                    binding,
                    request,
                    relation,
                    &input,
                    qualification,
                    None,
                    span,
                    custody,
                    Some(effect),
                    held,
                    |held| {
                        root.installed().ok_or(Error::Scope)?;
                        let translation = &work
                            .prepared
                            .as_ref()
                            .expect("original prepared translation")
                            .native;
                        if crate::basis::nest::logical_range(translation.range()) != relation.range
                            || translation.physical() != physical
                            || translation.access() != leaf
                            || translation.privilege() != privilege
                            || translation.phase() != TranslationPhase::Prepared
                        {
                            return Err(Error::Scope);
                        }
                        if let Some(publish) = publish {
                            let Placement::Reserved(span) = relation.placement else {
                                return Err(Error::Scope);
                            };
                            if span != publish.original.terms.span {
                                return Err(Error::Scope);
                            }
                            let interval = held
                                .access(binding.state())
                                .expect("original Nest")
                                .span_observation(span)?
                                .range;
                            MemoSource::validate(
                                publish,
                                held,
                                interval,
                                relation.range,
                                relation.target,
                            )?;
                        }
                        Ok(work)
                    },
                    |work, id, _| {
                        work.publish_effect(effect, id);
                        Installation::Pending
                    },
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
        replacement: Option<(&'static UseReceiver, UseId)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.projection_editor()
            .begin_protect::<{ 3 + BoundSource::TURNS + 3 * CHAIN_TURNS + HOLDING_TURNS }>(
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
        replacement: Option<(&'static UseReceiver, UseId)>,
        receiver: &'static ProtectCompletion,
        mode: TurnMode,
    ) -> Result<ProtectId, Error> {
        let revision =
            self.projection_editor()
                .begin_protect::<{ 4 + BoundSource::TURNS + 3 * CHAIN_TURNS + HOLDING_TURNS }>(
                    id,
                    revision,
                    rights,
                    replacement,
                    None,
                    Some(receiver),
                    mode,
                )?;
        Ok(ProtectId {
            projection: id,
            revision,
        })
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) fn protect_selected(
        &mut self,
        request: ProtectRequest,
        replacement: Option<(&'static UseReceiver, UseId)>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.begin_protect::<{ 4 + BoundSource::TURNS + 3 * CHAIN_TURNS + 2 * HOLDING_TURNS }>(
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
        replacement: Option<(&'static UseReceiver, UseId)>,
        operation: Option<HoldingAccess<DeckPermit>>,
        completion: Option<&'static ProtectCompletion>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        if id.context() != self.binding.context() {
            return Err(Error::Scope);
        }
        if self.work.has_preparation() || self.work.is_editing() || self.root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let (_, native) = self.root.installed().ok_or(Error::Scope)?;
        if !native.is_current() {
            return Err(Error::Scope);
        }
        let binding = self.binding;
        let qualification = self.qualification;
        let input = replacement
            .map(|(receiver, id)| projection_input(receiver, id).map(|(input, _)| input))
            .transpose()
            .map_err(Error::Cell)?;
        let (effect, range, original_rights) = binding
            .state()
            .acquire(|state| state.protection_position(id, revision, qualification))??;
        let leaf = match (original_rights, rights, input.is_some()) {
            (Rights::READ_WRITE | Rights::READ_EXECUTE, Rights::READ, false) => {
                LeafAccess::ReadOnly
            }
            (Rights::READ, Rights::READ_WRITE, true) => LeafAccess::ReadWrite,
            (Rights::READ, Rights::READ_EXECUTE, true) => LeafAccess::ReadExecute,
            _ => return Err(Error::Scope),
        };
        let ticket = EffectTicket {
            slot: effect.local.ok_or(Error::Scope)?,
            projection: id,
        };
        let translation = self.work.effect(ticket)?;
        if crate::basis::nest::logical_range(translation.range()) != range {
            return Err(Error::Scope);
        }
        let native_rights = self::rights(translation.access());
        if native_rights != original_rights {
            return Err(Error::Cell(cell::Error::Access));
        }
        let physical = translation.physical();
        let protection = translation.prepare_protection(leaf).map_err(Error::Table)?;
        let result = binding.locator().protect::<TURNS>(
            id,
            revision,
            rights,
            input.as_ref(),
            operation,
            completion,
            qualification,
            effect,
            range,
            physical,
            native_rights,
            mode,
            || {
                self.work
                    .lease(ticket)
                    .expect("preflighted original effect");
                self.work.editing_mut(ticket).begin_protection(protection);
            },
        );
        self.work.return_pending();
        result
    }
}

impl Editor<'_, '_, '_> {
    pub(crate) fn observe_recovery_mapping(
        &self,
        id: ViewId,
        publish: &Publish,
        input: &UseCandidate,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let qualification = self.qualification;
        let binding = self.binding.locator();
        let mapping = id.mapping();
        let admission = binding.view_admission(id)?;
        let mut workspace = TurnWorkspace::<
            { 3 + PROJECTION_TURNS + BoundSource::TURNS + 2 * HOLDING_TURNS + CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; PROJECTION_PINS + BoundSource::PINS + 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        admission.plan(&mut plan)?;
        publish.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            let state = held.access(binding.state()).expect("original Nest");
            let target = input.region();
            let (range, span) =
                state.recovery_memo_target(mapping, publish.original.terms.span, target)?;
            let audience =
                state.source_audience(self.binding.context(), qualification, input.audience)?;
            input.check_prepared(held, audience).map_err(Error::Cell)?;
            publish.validate(held, span, range, target)?;
            self.root.installed().ok_or(Error::Scope)?;
            let revision =
                admission.with_refreshed_view(binding, held, qualification, |view, _| {
                    let native = self.work.effect(effect_ticket(view.projection(), id)?)?;
                    if view.projection().phase() != ViewPhase::Active
                        || !view.projection().rights().covers(publish.rights)
                        || native.phase() != TranslationPhase::Active
                        || native.privilege() != publish.privilege
                    {
                        return Err(Error::Shut);
                    }
                    Ok(view.projection().revision())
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
        receiver: &'static UseReceiver,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        unsafe {
            self.projection_editor()
                .publish_recovery(attempt, input, receiver, permit, mode)
        }
    }
}
impl Editor<'_, '_, '_> {
    pub(crate) unsafe fn publish_recovery(
        &mut self,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static UseReceiver,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let binding = self.binding;
        let original = binding.state().acquire(|s| s.request_snapshot(attempt))??;
        if original.terms.context != binding.context() {
            return Err(Error::Scope);
        }
        match original.decision {
            RecoveryDecision::Published {
                input: prior,
                projection,
                ..
            } if prior == input => return Ok(projection),
            RecoveryDecision::Published { .. } => return Err(Error::Conflict),
            RecoveryDecision::Cancelled => return Err(Error::Shut),
            RecoveryDecision::Waiting => {}
        }
        let (source, extent) = binding
            .state()
            .acquire(|s| s.checked_recovery_extent(original.terms))??;
        let prepared = receiver
            .discover_access(input.access)
            .map_err(Error::Cell)?;
        let existing = binding
            .state()
            .acquire(|state| state.memo_at(extent.range.start()))?;
        let work = Publish {
            binding,
            existing,
            source: source.source,
            original,
            grant: original.grant.ok_or(Error::Shut)?,
            input,
            rights: prepared.rights(),
            privilege: source.privilege(binding.context())?,
            permit,
        };
        if let Some(existing) = existing {
            let view = binding
                .state()
                .acquire(|state| state.at_endpoints(existing, binding.context()))??;
            if let Some(view) = view {
                return self.observe_recovery_mapping(view, &work, &prepared, mode);
            }
            let project = ProjectRequest {
                mapping: existing,
                context: binding.context(),
                rights: work.rights,
                permit,
            };
            return unsafe {
                self.project_checked(project, receiver, input.access, Some(&work), mode)
            };
        }
        self.publish_recovered_mapping(
            InternalAddress::new(extent.range.start().get()),
            receiver,
            &work,
            mode,
        )
    }

    // Only a new Mapping needs this workspace. Leave it off the stack when
    // the existing Mapping's Projection or observation takes its own Turn.
    #[inline(never)]
    fn publish_recovered_mapping(
        &mut self,
        address: InternalAddress,
        receiver: &'static UseReceiver,
        work: &Publish,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let candidate = self.map_input(
            Placement::Reserved(work.original.terms.span),
            address,
            receiver,
            work.input.access,
            Some(work.privilege),
            mode,
        )?;
        let mut workspace = TurnWorkspace::<
            { 5 + BoundSource::TURNS + 2 * CHAIN_TURNS + 2 * HOLDING_TURNS },
        >::new();
        let mut pins = [const { None }; BoundSource::PINS + 4 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.stage_map(&candidate, Some(work), &mut plan, mode)?;
        let result = plan
            .acquire(mode, |held| {
                let projection =
                    self.publish_map(held, &candidate, Some(work), Some(work.permit))?;
                work.record(held, projection, 1);
                Ok(projection)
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
        let mapping = self
            .locator()
            .state()
            .acquire(|state| state.revoked_span_memo(self.id(), id))??;
        if let Some(mapping) = mapping.1 {
            self.binding().owner().begin_unmap(mapping)?;
            if let Some(id) = self
                .locator()
                .state()
                .acquire(|state| state.at_endpoints(mapping, self.context()))??
            {
                unsafe { self.advance_projection(id, mode) }?;
            }
            return Ok(Progress::Pending);
        }
        if mapping.0 {
            return Ok(Progress::Pending);
        }
        self.finish_release_span(id)?;
        Ok(Progress::Retired)
    }
}

impl Editor<'_, '_, '_> {
    // Release only the original projection. The last native withdrawal owns
    // the address index and any observation of the original Mapping.
    fn settle_projection(&mut self, id: ViewId, mode: TurnMode) -> Result<ViewProgress, Error> {
        let work = self
            .work
            .active
            .as_ref()
            .filter(|work| work.id() == id)
            .ok_or(Error::State)?;
        let translation = self.work.editing(work.ticket());
        if translation.phase() != TranslationPhase::Removed {
            return Err(Error::Cell(cell::Error::Access));
        }
        let result = self.binding.locator().settle_projection(
            id,
            crate::basis::nest::logical_range(translation.range()),
            Some(work.ticket().slot),
            translation.physical(),
            rights(translation.access()),
            mode,
        )?;
        self.work.settle();
        Ok(result)
    }
}
