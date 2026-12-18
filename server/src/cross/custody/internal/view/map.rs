//! One first-View admission for ordinary, resident and recovered mappings.
use super::{Custody, Editor, Publish, view_leaf};
use crate::{
    basis::{
        cell::{self, UseCandidate, UseId, UseReceiver, table::TableError},
        flat::{RecoveryWindow, ResidentPage},
        nest::{Error, SpanId, ViewId},
        pend::{CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS},
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use metal::{
    memory::mmu::{internal::TranslationPhase, treaty::Privilege},
    model::InternalAddress,
};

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
        receiver: &'static UseReceiver,
        access: UseId,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        unsafe {
            self.view_editor()
                .map_checked::<{ 5 + CHAIN_TURNS + HOLDING_TURNS }, { 2 * HOLDING_PINS }>(
                    Source::Ordinary(placement.into()),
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
        receiver: &'static UseReceiver,
        access: UseId,
        page: &ResidentPage<'_>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        unsafe {
            self.view_editor().map_checked::<
                { 5 + RecoveryWindow::TURNS + CHAIN_TURNS + HOLDING_TURNS },
                { RecoveryWindow::PINS + 2 * HOLDING_PINS },
            >(Source::Resident(span, page), address, &input, mode)
        }
    }
}

// Only a Recovery can select the original request's user translation and
// commit its decision. A resident source must name an ordinary Span.
pub(super) enum Source<'a> {
    Ordinary(Option<SpanId>),
    Resident(SpanId, &'a ResidentPage<'a>),
    Recovery(&'a Publish),
}

impl Editor<'_, '_, '_> {
    // Allocate only the calling path's workspace. In particular, observing
    // or projecting an existing Memo must not pay for this stack frame.
    #[inline(never)]
    pub(super) unsafe fn map_checked<const TURNS: usize, const PINS: usize>(
        &mut self,
        source: Source<'_>,
        address: InternalAddress,
        input: &UseCandidate,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        let (placement, privilege, permit) = match source {
            Source::Ordinary(placement) => (placement, Privilege::Kernel, None),
            Source::Resident(span, _) => (Some(span), Privilege::Kernel, None),
            Source::Recovery(request) => {
                (Some(request.span), request.privilege, Some(request.permit))
            }
        };
        let leaf = view_leaf(input).map_err(Error::Cell)?;
        let physical = input.physical();
        let range = crate::basis::nest::logical_range(
            address.range(physical.length()).ok_or(Error::Scope)?,
        );
        let binding = self.binding;
        let qualification = self.qualification;
        let (authorization, custody) = binding.state().acquire(|state| {
            state.memo_position(binding, placement, range, permit.is_some())?;
            // Existing address ownership keeps its Conflict result. A distinct
            // address cannot enter this custody's unfinished native wave.
            if self.work.has_preparation() || self.work.is_editing() {
                return Err(Error::Busy);
            }
            state.prepare_memo(binding)?;
            let authorization = match placement {
                Some(span) => state.span_authorization(span)?,
                None => None,
            };
            let custody = state.custody_position(binding)?.ok_or(Error::Scope)?;
            Ok::<_, Error>((authorization, custody))
        })??;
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
        match source {
            Source::Ordinary(_) => {}
            Source::Resident(_, page) => page.plan(&mut plan).map_err(Error::Flat)?,
            Source::Recovery(request) => request.plan(&mut plan)?,
        }
        if let Some(grant) = authorization {
            grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        let translation = self
            .prepare_native(address, physical, leaf, privilege, mode)
            .map_err(Error::Table)?;
        self.work.stage(slot, input.id(), translation);
        let result = plan
            .acquire(mode, |held| {
                let root = &*self.root;
                let work = &mut *self.work;
                let view = crate::cross::custody::view::publish_map(
                    binding,
                    placement,
                    range,
                    input,
                    qualification,
                    None,
                    permit,
                    authorization,
                    custody,
                    permit.is_some(),
                    held,
                    |held| {
                        root.installed().ok_or(Error::Scope)?;
                        match source {
                            Source::Ordinary(_) => {}
                            Source::Resident(span, page) => {
                                let interval = held
                                    .access(binding.state())
                                    .expect("original Nest")
                                    .span_observation(span)?
                                    .range;
                                check_resident(page, held, interval, range, input.slice())?;
                            }
                            Source::Recovery(request) => request.validate(held, range, input)?,
                        }
                        let translation = work.staged(input.id())?;
                        if translation.phase() != TranslationPhase::Prepared
                            || translation.physical() != physical
                            || crate::basis::nest::logical_range(translation.range()) != range
                            || translation.access() != leaf
                            || translation.privilege() != privilege
                        {
                            return Err(Error::Cell(cell::Error::Scope));
                        }
                        Ok(work)
                    },
                    |work, id, _| core::ops::ControlFlow::Break(work.accept(input.id(), id)),
                )?;
                if let Source::Recovery(request) = source {
                    request.record(held, view, 1);
                }
                Ok(view)
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        if result.is_err() {
            self.cancel_preparation(mode)?;
        }
        result
    }
}

fn check_resident(
    page: &ResidentPage<'_>,
    held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    span: limen_treaty::model::NestRange,
    target: limen_treaty::model::NestRange,
    region: cell::Slice,
) -> Result<(), Error> {
    let coordinates = page.coordinates();
    let size = coordinates.granule.get();
    if size != metal::memory::mmu::internal::PAGE_BYTES
        || !span.covers(target)
        || !span.start().get().is_multiple_of(size)
    {
        return Err(Error::Scope);
    }
    let selected = coordinates
        .locate(span, target.start())
        .filter(|page| page.range == target)
        .ok_or(Error::Flat(crate::basis::flat::Error::Scope))?;
    page.validate_page(held, selected.offset, region)
        .map_err(Error::Flat)
}
