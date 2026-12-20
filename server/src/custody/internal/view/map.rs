//! One first-View admission for ordinary, resident and recovered mappings.
use super::{Custody, Editor, MAP_PINS, MAP_TURNS, view_leaf};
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
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};
use core::ops::ControlFlow;
use metal::{
    memory::mmu::internal::{Translation, TranslationPhase},
    model::InternalAddress,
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
        let result = plan
            .acquire(mode, |held| custody.map(&position, input, &mut *self, held))
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}
