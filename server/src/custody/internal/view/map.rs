//! CPU Map and Project share one preparation handoff. Before adoption
//! cancellation belongs to this editor. After adoption only the exact
//! View can drive the retained native translation through withdrawal.
use super::{
    Custody, Editor, MAP_PINS, MAP_TURNS, ProjectRequest, RECOVERY_PINS, RECOVERY_TURNS,
    Resolution, view_leaf,
};
use crate::{
    basis::{
        hold::{RecoveryWindow, ResidentPage},
        mapping::{
            CustodyPosition, Destination, Error, Native, Placement, Qualification, SpanId, ViewId,
        },
        material::{
            self, grip,
            table::{CellPage, TableError},
        },
    },
    custody::effect::Staged,
    utils::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace},
    },
};
use core::ops::ControlFlow;
use metal::{
    memory::mmu::{
        internal::{Translation, TranslationPhase, Usage},
        treaty::{LeafAccess, Privilege},
    },
    model::{InternalAddress, PhysicalRange},
};

impl<'native, 'turn> Native<'turn> for &'native mut Editor<'_, '_, '_> {
    type Work = Staged<'native, Translation<CellPage>>;

    fn qualification(&self, at: CustodyPosition) -> Result<&'static Qualification, Error> {
        if self.binding != at.deck() {
            return Err(Error::Scope);
        }
        Ok(self.qualification)
    }

    fn check(
        self,
        _: &mut TurnAccess<'turn>,
        target: &Destination<'_>,
        input: &grip::Hint,
    ) -> Result<Self::Work, Error> {
        self.root.installed().ok_or(Error::Scope)?;
        let staged = self.work.staged(input.id())?;
        let translation = staged.native();
        if target.is_direct()
            || translation.phase() != TranslationPhase::Prepared
            || translation.physical() != input.physical()
            || crate::basis::nest::logical_range(translation.range()) != target.range()
            || translation.access() != super::leaf(input.rights()).map_err(Error::Cell)?
            || translation.privilege() != target.privilege()
        {
            return Err(match target {
                Destination::First(_) => Error::Cell(material::Error::Scope),
                Destination::Existing(..) => Error::Scope,
            });
        }
        Ok(staged)
    }

    fn install(
        work: Self::Work,
        id: ViewId,
        _: &mut TurnAccess<'turn>,
    ) -> ControlFlow<Slot, Option<Slot>> {
        ControlFlow::Break(work.accept(id))
    }
}

impl Editor<'_, '_, '_> {
    fn prepare_native(
        root: &mut Usage<'_, '_, CellPage>,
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
            root,
            address,
            physical.start(),
            physical.length(),
            access,
            mode,
        )
    }
}

impl Custody<'_, '_> {
    /// Consume a Prepared access only if the selected placement, Cell authority,
    /// Memo slot and retained native leaf can jointly admit it.
    /// Failure leaves the original preparation in its original receiver.
    ///
    /// # Safety
    /// The original source's mapped RAM has compatible Normal attributes.
    /// The target interval is not required for the root's execution/stack
    /// or table access continuity; this is the admitted exclusive local
    /// Processor scope, not a remote or device translation.
    pub unsafe fn map(
        &mut self,
        placement: impl Into<Option<SpanId>>,
        address: InternalAddress,
        receiver: &'static grip::Palm,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        unsafe {
            self.view_editor().map_checked::<MAP_TURNS, MAP_PINS>(
                Placement::Ordinary(placement.into()),
                address,
                &input,
                mode,
            )
        }
    }

    /// Map one original Resident source page into an ordinary reserved CPU span.
    /// Both original roles, the publication and the Cell are checked in the
    /// same Turn that accepts the access. This is a one-shot source selection.
    ///
    /// # Safety
    /// The local native mapping requirements of [Self::map] apply.
    pub unsafe fn map_resident(
        &mut self,
        span: SpanId,
        address: InternalAddress,
        receiver: &'static grip::Palm,
        access: grip::Id,
        page: &ResidentPage<'_>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        unsafe {
            self.view_editor().map_checked::<
                { MAP_TURNS + RecoveryWindow::TURNS },
                { MAP_PINS + RecoveryWindow::PINS },
            >(Placement::Resident(span, page), address, &input, mode)
        }
    }
}

impl Editor<'_, '_, '_> {
    // Allocate only the calling path's workspace. In particular, observing
    // or projecting an existing Memo must not pay for this stack frame.
    #[inline(never)]
    pub(super) unsafe fn map_checked<const TURNS: usize, const PINS: usize>(
        &mut self,
        source: Placement<'_>,
        address: InternalAddress,
        input: &grip::Hint,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let privilege = source.privilege();
        let leaf = view_leaf(input).map_err(Error::Cell)?;
        let physical = input.physical();
        let range = crate::basis::nest::logical_range(
            address.range(physical.length()).ok_or(Error::Scope)?,
        );
        let binding = self.binding;
        let qualification = self.qualification;
        let (position, custody) = binding.prepare_map(
            source,
            range,
            self.work.has_preparation() || self.work.is_editing(),
        )?;
        if self.root.has_pending_edit() {
            return Err(Error::Table(TableError::State));
        }
        if !self
            .root
            .admits_span(super::super::range(range), mode)
            .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let slot = self.work.free_effect()?;
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { None }; PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        qualification.plan(&mut plan)?;
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        position.plan(&mut plan)?;
        let translation = Self::prepare_native(self.root, address, physical, leaf, privilege, mode)
            .map_err(Error::Table)?;
        slot.stage(input.id(), translation);
        let admitted = plan.acquire(mode, |held| custody.map(&position, input, &mut *self, held));
        self.finish_preparation(admitted, mode)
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

    pub(super) fn check_project(&self, request: ProjectRequest) -> Result<(), Error> {
        self.root.installed().ok_or(Error::Scope)?;
        self.check_edit(request.deck())
    }

    // Discovery supplies the plan only. Adoption must still resolve the
    // original preparation and source under the complete publication Turn.
    pub(super) unsafe fn project_checked(
        &mut self,
        request: ProjectRequest,
        input: &grip::Hint,
        publish: Option<&Resolution>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let binding = self.binding;
        let qualification = self.qualification;
        let leaf = view_leaf(input).map_err(Error::Cell)?;
        let (position, custody) = binding.state().acquire(|state| {
            let (position, _) = state.project_position(&request)?;
            let custody = state
                .custody_position(request.deck())?
                .ok_or(Error::Scope)?;
            Ok::<_, Error>((position, custody))
        })??;
        let relation = position.relation();
        if input.rights() != request.rights
            || input.slice() != relation.target
            || !self
                .root
                .admits_span(super::super::range(relation.range), mode)
                .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let (recovery, privilege) = binding
            .state()
            .acquire(|state| state.project_source(relation.placement, request, publish))??;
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
            publish.plan_grant(&mut plan)?;
        }
        position.plan_span(&mut plan)?;
        let translation = Self::prepare_native(
            self.root,
            super::super::range(relation.range).start(),
            physical,
            leaf,
            privilege,
            mode,
        )
        .map_err(Error::Table)?;
        effect.stage(input.id(), translation);
        let admitted = plan.acquire(mode, |held| {
            custody.project(&position, input, publish, &mut *self, held)
        });
        self.finish_preparation(admitted, mode)
    }
}

impl Custody<'_, '_> {
    /// Settle an unaccepted native preparation. It never wrote a leaf.
    pub fn cancel_preparation(&mut self, mode: TurnMode) -> Result<(), Error> {
        self.view_editor().cancel_preparation(mode)
    }
}

impl Editor<'_, '_, '_> {
    // Failure to acquire and refusal under the Turn leave the same private
    // claim. Cancellation can itself be interrupted. Only a successful
    // adoption moved this claim to the View, even if no leaf is active yet.
    fn finish_preparation(
        &mut self,
        admitted: Result<Result<ViewId, Error>, TurnAcquireError>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let refusal = match admitted {
            Ok(Ok(id)) => {
                debug_assert!(!self.work.has_preparation());
                return Ok(id);
            }
            Ok(Err(error)) => error,
            Err(error) => error.into(),
        };
        debug_assert!(self.work.has_preparation());
        self.cancel_preparation(mode)?;
        Err(refusal)
    }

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
