//! Joint Map and Project acceptance with exact native preparation handoff.
use crate::{
    basis::{
        cell,
        hold::ResidentPage,
        mapping::{
            CustodyPosition, DeckId, DeckPermit, Error, Qualification, SpanId, State, ViewId,
            view::{ProjectPosition, View},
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

/// A provider can inspect the original address and privilege. Neither
/// a new placement nor an existing Memo supplies admission authority.
pub(crate) enum Destination<'a> {
    First(&'a MapPosition<'a>),
    Existing(&'a ProjectPosition<'a>, Option<&'a Resolution>),
}

impl Destination<'_> {
    pub(crate) fn is_direct(&self) -> bool {
        matches!(self, Self::First(first) if matches!(first.source, Placement::Direct(_)))
    }

    pub(crate) fn range(&self) -> NestRange {
        match self {
            Self::First(first) => first.range,
            Self::Existing(original, _) => original.memo.range,
        }
    }

    pub(crate) fn privilege(&self) -> Privilege {
        match self {
            Self::First(first) => first.source.privilege(),
            Self::Existing(_, work) => work.map_or(Privilege::Kernel, Resolution::privilege),
        }
    }

    /// Recheck the selected source after the native check. Both grants
    /// come from the same discovery that supplied the range and privilege.
    pub(super) fn grants(
        &self,
        deck: DeckId,
        held: &mut TurnAccess<'_>,
        input: &grip::Hint,
    ) -> Result<(Option<HoldingAccess<DeckPermit>>, Option<Registration>), Error> {
        match self {
            Self::First(first) => {
                first.source.check(deck, held, first.range, input)?;
                Ok((first.source.permit(), first.grant))
            }
            Self::Existing(original, resolution) => {
                let request = original.request;
                if let Some(work) = resolution {
                    if work.existing() != Some(request.memo())
                        || work.permit() != request.permit
                        || original.memo.placement != Some(work.span())
                    {
                        return Err(Error::Scope);
                    }
                    work.validate(held, original.memo.range, input)?;
                }
                Ok((Some(request.permit), original.grant))
            }
        }
    }
}

/// One actual provider participates in admission. The checked work keeps
/// its original borrow through the last fallible check. Only the idle
/// device tree needs the Turn to access its protected descriptor.
pub(crate) trait Native<'turn>: Sized {
    type Work;

    fn qualification(&self, at: CustodyPosition) -> Result<&'static Qualification, Error>;

    fn selection(&self) -> Option<Audience> {
        None
    }

    fn check(
        self,
        held: &mut TurnAccess<'turn>,
        target: &Destination<'_>,
        input: &grip::Hint,
    ) -> Result<Self::Work, Error>;

    /// Transfer the same work after the physical and logical grants commit.
    /// A deferred effect must occupy a position until actual completion.
    fn install(
        work: Self::Work,
        id: ViewId,
        held: &mut TurnAccess<'turn>,
    ) -> ControlFlow<Slot, Option<Slot>>;
}

/// The caller brings exactly the evidence for its path. A one-shot
/// resident selection uses ordinary placement and never charges the Pager.
pub(crate) enum Placement<'a> {
    Ordinary(Option<SpanId>),
    Direct(&'a HoldingAccess<DeckPermit>),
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
            Self::Direct(permit) => Some(**permit),
            Self::Recovery(work) => Some(work.permit()),
        }
    }

    fn resolution(&self) -> Option<&Resolution> {
        match self {
            Self::Recovery(work) => Some(work),
            _ => None,
        }
    }

    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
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

/// Discovery binds the original Span grant to the placement it came
/// from. A caller may plan that grant but cannot substitute another one.
pub(crate) struct MapPosition<'a> {
    source: Placement<'a>,
    range: NestRange,
    grant: Option<Registration>,
}

impl<'a> MapPosition<'a> {
    pub(crate) fn direct(range: NestRange, permit: &'a HoldingAccess<DeckPermit>) -> Self {
        Self {
            source: Placement::Direct(permit),
            range,
            grant: None,
        }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.source.plan(plan)?;
        if let Some(grant) = self.grant {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        Ok(())
    }
}

impl DeckId {
    /// Discover the exact Span registration and custody position before
    /// private staging. Keep the selected source outside the Nest Turn.
    pub(crate) fn prepare_map<'a>(
        self,
        source: Placement<'a>,
        range: NestRange,
        editing: bool,
    ) -> Result<(MapPosition<'a>, CustodyPosition), Error> {
        let span = source.span();
        let (grant, custody) = self.state().acquire(|state| {
            state.memo_position(self, span, range, source.resolution())?;
            // Address conflicts precede a busy native owner, including
            // conflicts with an address that is still being withdrawn.
            if editing {
                return Err(Error::Busy);
            }
            state.prepare_memo(self)?;
            let grant = span
                .map(|id| state.span_authorization(id))
                .transpose()?
                .flatten();
            let custody = state.custody_position(self)?.ok_or(Error::Scope)?;
            Ok((grant, custody))
        })??;
        Ok((
            MapPosition {
                source,
                range,
                grant,
            },
            custody,
        ))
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

impl CustodyPosition {
    /// Publish a first address relation. The original native preparation stays
    /// with its actual owner until all logical and source checks have succeeded.
    pub(crate) fn map<'turn, N: Native<'turn>>(
        self,
        original: &MapPosition<'_>,
        input: &grip::Hint,
        native: N,
        held: &mut TurnAccess<'turn>,
    ) -> Result<ViewId, Error> {
        let binding = self.deck();
        let qualification = native.qualification(self)?;
        let source = &original.source;
        let range = original.range;
        let placement = source.span();
        qualification.check_open(held)?;
        if let Some(permit) = source.permit()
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
        state.deck(binding)?.check_custody(self.slot)?;
        let span = match placement {
            Some(span) => state.span_authorization(span)?,
            None => None,
        };
        if span != original.grant {
            return Err(Error::Busy);
        }
        let audience = audience(state, binding, qualification, input, native.selection())?;
        let view = View::adopt(
            input,
            id,
            audience,
            qualification,
            Destination::First(original),
            native,
            held,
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
    /// registrations. The existing Memo stays live even after a refusal.
    pub(crate) fn project<'turn, N: Native<'turn>>(
        self,
        original: &ProjectPosition<'_>,
        input: &grip::Hint,
        resolution: Option<&Resolution>,
        native: N,
        held: &mut TurnAccess<'turn>,
    ) -> Result<ViewId, Error> {
        let binding = self.deck();
        let request = original.request;
        if request.deck() != binding {
            return Err(Error::Scope);
        }
        let qualification = native.qualification(self)?;
        qualification.check_open(held)?;
        let permit = request.permit.resolve(held).map_err(Error::Pend)?;
        if !permit.admits_project(request.deck()) {
            return Err(Error::Scope);
        }
        let state = held.access(binding.state()).expect("original Nest");
        state.deck(binding)?.check_custody(self.slot)?;
        let (current, id) = state.project_position(request)?;
        if current.grant != original.grant || current.memo != original.memo {
            return Err(Error::Busy);
        }
        let current = current.memo;
        if input.rights() != request.rights
            || input.slice() != current.target
            || input.physical().length()
                != metal::model::ByteLength::new(current.range.length().get())
        {
            return Err(Error::Scope);
        }
        let recoverable = state.has_recoverable_contents(current.placement)?;
        let audience = audience(state, binding, qualification, input, native.selection())?;
        if recoverable {
            let ceiling = binding
                .locator()
                .recovery_ceiling(request.memo(), held)?
                .ok_or(Error::Shut)?;
            if !ceiling.covers(request.rights) || !permit.admits_recovery(request.deck()) {
                return Err(Error::Scope);
            }
        }
        let view = View::adopt(
            input,
            id,
            audience,
            qualification,
            Destination::Existing(original, resolution),
            native,
            held,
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
