//! Joint Map and Project acceptance with exact native preparation handoff.
use crate::{
    basis::{
        cell,
        hold::ResidentPage,
        mapping::{
            CustodyPosition, DeckId, DeckPermit, Error, MemoObservation, ProjectRequest,
            Qualification, SpanId, State, ViewId, view::View,
        },
        material::{Audience, grip},
        pager::Resolution,
        pend::{HoldingAccess, Registration},
    },
    utils::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};
use core::ops::ControlFlow;
use limen_treaty::model::NestRange;
use metal::memory::mmu::treaty::Privilege;

/// The caller brings exactly the evidence for its path. A one-shot
/// resident selection uses ordinary placement and never charges the Pager.
pub(crate) enum Placement<'a> {
    Ordinary(Option<SpanId>),
    Direct(HoldingAccess<DeckPermit>),
    Resident(SpanId, &'a ResidentPage<'a>),
    Recovery(&'a Resolution),
}

impl Placement<'_> {
    fn span(&self) -> Option<SpanId> {
        match self {
            Self::Ordinary(span) => *span,
            Self::Direct(_) => None,
            Self::Resident(span, _) => Some(*span),
            Self::Recovery(work) => Some(work.span()),
        }
    }

    fn permit(&self) -> Option<HoldingAccess<DeckPermit>> {
        match self {
            Self::Ordinary(_) | Self::Resident(..) => None,
            Self::Direct(permit) => Some(*permit),
            Self::Recovery(work) => Some(work.permit()),
        }
    }

    fn resolution(&self) -> Option<&Resolution> {
        match self {
            Self::Recovery(work) => Some(work),
            _ => None,
        }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self {
            Self::Ordinary(_) => Ok(()),
            Self::Direct(permit) => permit.plan(plan).map_err(Error::Pend),
            Self::Resident(_, page) => page.plan(plan).map_err(Error::Flat),
            Self::Recovery(work) => work.plan(plan),
        }
    }

    pub(crate) fn privilege(&self) -> Privilege {
        self.resolution()
            .map_or(Privilege::Kernel, Resolution::privilege)
    }

    fn check(
        &self,
        binding: DeckId,
        held: &mut TurnAccess<'_>,
        range: NestRange,
        input: &grip::Hint,
    ) -> Result<(), Error> {
        match self {
            Self::Ordinary(_) | Self::Direct(_) => Ok(()),
            Self::Resident(span, page) => {
                let interval = held
                    .access(binding.state())
                    .expect("original Nest")
                    .span_observation(*span)?
                    .range;
                check_resident(page, held, interval, range, input.slice())
            }
            Self::Recovery(work) => work.validate(held, range, input),
        }
    }
}

impl State {
    /// Native staging needs a snapshot of the actual Span registration
    /// and custody position. Only the final Turn can create the Memo.
    pub(crate) fn prepare_map(
        &self,
        deck: DeckId,
        source: &Placement<'_>,
        range: NestRange,
        editing: bool,
    ) -> Result<(Option<Registration>, CustodyPosition), Error> {
        let span = source.span();
        self.memo_position(deck, span, range, source.resolution())?;
        // Address conflicts precede a busy native owner. Preserve this
        // ordering even when the occupied record is being withdrawn.
        if editing {
            return Err(Error::Busy);
        }
        self.prepare_memo(deck)?;
        let authorization = span
            .map(|id| self.span_authorization(id))
            .transpose()?
            .flatten();
        let custody = self.custody_position(deck)?.ok_or(Error::Scope)?;
        Ok((authorization, custody))
    }
}

fn audience(
    state: &mut State,
    binding: DeckId,
    qualification: &'static Qualification,
    input: &grip::Hint,
    pier: Option<Audience>,
) -> Result<Audience, Error> {
    match pier {
        Some(selection) if selection.is_source_selection() => Ok(selection),
        Some(_) => Err(Error::Scope),
        None => state.source_audience(binding, qualification, input.audience),
    }
}

impl DeckId {
    /// Publish a first address relation. The original native preparation stays
    /// with its actual owner until all logical and source checks have succeeded.
    /// `check` cannot publish a reachable effect. After access acceptance,
    /// `transfer` must only perform its infallible original native handoff.
    pub(crate) fn map<'turn, Native>(
        self,
        source: Placement<'_>,
        range: NestRange,
        input: &grip::Hint,
        qualification: &'static Qualification,
        pier: Option<Audience>,
        original_span: Option<Registration>,
        custody: CustodyPosition,
        held: &mut TurnAccess<'turn>,
        check: impl FnOnce(&mut TurnAccess<'turn>) -> Result<Native, Error>,
        transfer: impl FnOnce(Native, ViewId, &mut TurnAccess<'turn>) -> ControlFlow<Slot, Option<Slot>>,
    ) -> Result<ViewId, Error> {
        let binding = self;
        let placement = source.span();
        let permit = source.permit();
        qualification.check_open(held)?;
        if let Some(permit) = permit
            && !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_project(binding)
        {
            return Err(Error::Scope);
        }
        let state = held.access(binding.state()).expect("original Nest");
        let position = state.memo_position(binding, placement, range, source.resolution())?;
        let bytes = input.slice().bytes;
        if bytes.length().get() != range.length().get() {
            return Err(Error::Scope);
        }
        let id = state.prepare_memo(binding)?;
        if custody.deck() != binding {
            return Err(Error::Scope);
        }
        if state.custody_position(binding)? != Some(custody) {
            return Err(Error::Scope);
        }
        let span = match placement {
            Some(span) => state.span_authorization(span)?,
            None => None,
        };
        if span != original_span {
            return Err(Error::Busy);
        }
        let audience = audience(state, binding, qualification, input, pier)?;
        let native = check(held)?;
        source.check(binding, held, range, input)?;
        let view = View::adopt(
            input,
            id,
            audience,
            qualification,
            permit,
            span,
            held,
            |held| transfer(native, id, held),
        )?;
        held.access(binding.state())
            .expect("original Nest")
            .publish_memo(position, placement, bytes.start(), id, view);
        if let Some(work) = source.resolution() {
            work.record(held, id, 1);
        }
        Ok(id)
    }

    /// Add one independent view to an unchanged address relation. Span authority
    /// and the receiving Deck's Project permission remain separate original
    /// registrations. Native-specific geometry and reachability stay in `check`.
    pub(crate) fn project<'turn, Native>(
        self,
        request: ProjectRequest,
        original: MemoObservation,
        input: &grip::Hint,
        qualification: &'static Qualification,
        pier: Option<Audience>,
        original_span: Option<Registration>,
        custody: CustodyPosition,
        resolution: Option<&Resolution>,
        held: &mut TurnAccess<'turn>,
        check: impl FnOnce(&mut TurnAccess<'turn>) -> Result<Native, Error>,
        transfer: impl FnOnce(Native, ViewId, &mut TurnAccess<'turn>) -> ControlFlow<Slot, Option<Slot>>,
    ) -> Result<ViewId, Error> {
        let binding = self;
        if request.deck() != binding || custody.deck() != binding {
            return Err(Error::Scope);
        }
        qualification.check_open(held)?;
        let permit = request.permit.resolve(held).map_err(Error::Pend)?;
        if !permit.admits_project(request.deck()) {
            return Err(Error::Scope);
        }
        let state = held.access(binding.state()).expect("original Nest");
        if state.custody_position(binding)? != Some(custody) {
            return Err(Error::Scope);
        }
        let (current, id, span) = state.project_position(request)?;
        if span != original_span || current != original {
            return Err(Error::Busy);
        }
        if input.rights() != request.rights
            || input.slice() != current.target
            || input.physical().length()
                != metal::model::ByteLength::new(current.range.length().get())
        {
            return Err(Error::Scope);
        }
        let recoverable = state.has_recoverable_contents(current.placement)?;
        let audience = audience(state, binding, qualification, input, pier)?;
        if recoverable {
            let ceiling = binding
                .locator()
                .recovery_ceiling(request.memo(), held)?
                .ok_or(Error::Shut)?;
            if !ceiling.covers(request.rights) || !permit.admits_recovery(request.deck()) {
                return Err(Error::Scope);
            }
        }
        let native = check(held)?;
        if let Some(work) = resolution {
            if work.existing() != Some(request.memo())
                || work.permit() != request.permit
                || current.placement != Some(work.span())
            {
                return Err(Error::Scope);
            }
            work.validate(held, current.range, input)?;
        }
        let view = View::adopt(
            input,
            id,
            audience,
            qualification,
            Some(request.permit),
            span,
            held,
            |held| transfer(native, id, held),
        )?;
        held.access(binding.state())
            .expect("original Nest")
            .link_view(id, view);
        if let Some(work) = resolution {
            work.record(held, id, 1);
        }
        Ok(id)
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
        .ok_or(Error::Flat(crate::basis::hold::Error::Scope))?;
    page.validate_page(held, selected.offset, region)
        .map_err(Error::Flat)
}
