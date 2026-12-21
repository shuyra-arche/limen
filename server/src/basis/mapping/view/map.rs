//! Joint Map and Project acceptance with exact native preparation handoff.
use crate::{
    basis::{
        cell,
        hold::ResidentPage,
        mapping::{
            CustodyPosition, DeckId, DeckPermit, Error, MemoId, MemoObservation, NestStorage,
            Phase, Qualification, SpanId, State, ViewId,
            view::{View, ViewStage},
        },
        material::{Audience, Rights, grip},
        pager::Resolution,
        pend::{HoldingAccess, Registration},
    },
    utils::{
        identity::treaty::{Key, Slot},
        index::list::Neighbours,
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
    fn grants(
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

/// The trusted address owner selects both endpoints. The receiving Deck
/// must still join the original Deck branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    memo: MemoId,
    deck: Key<()>,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProjectRequest {
    pub(crate) fn new(
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        rights: Rights,
    ) -> Result<Self, Error> {
        if memo.nest() != deck.nest() {
            return Err(Error::Scope);
        }
        Ok(Self {
            memo,
            deck: deck.local(),
            rights,
            permit,
        })
    }

    pub(crate) fn memo(self) -> MemoId {
        self.memo
    }

    pub fn deck(self) -> DeckId {
        DeckId::at(self.memo.nest(), self.deck)
    }
}

/// The immutable Memo and its original Span grant cross native preparation
/// together. The prospective View key is valid only in the final Turn.
pub(crate) struct ProjectPosition<'a> {
    request: &'a ProjectRequest,
    memo: MemoObservation,
    grant: Option<Registration>,
}

impl ProjectPosition<'_> {
    pub(crate) fn relation(&self) -> &MemoObservation {
        &self.memo
    }

    pub(crate) fn plan_span(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(grant) = self.grant {
            grant.plan_admission(plan).map_err(Error::Pend)?;
        }
        Ok(())
    }
}

impl State {
    pub(crate) fn project_position<'a>(
        &mut self,
        request: &'a ProjectRequest,
    ) -> Result<(ProjectPosition<'a>, ViewId), Error> {
        let deck = request.deck();
        if self.nest(deck.nest())?.phase != Phase::Living
            || self.deck(deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        let memo = self.memo(request.memo)?;
        let relation = memo.relation(request.memo, self);
        if !memo.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.memo, deck)?.is_some() {
            return Err(Error::Conflict);
        }
        self.allows_new_effect(relation.range)?;
        self.check_placement(deck.nest(), relation.placement, relation.range)?;
        let span = match relation.placement {
            Some(id) => self.span_authorization(id)?,
            None => None,
        };
        let id = ViewId::prepare(&self.views, request.memo, deck)?;
        Ok((
            ProjectPosition {
                request,
                memo: relation,
                grant: span,
            },
            id,
        ))
    }
}

impl NestStorage {
    pub fn prepare_project(
        &self,
        memo: MemoId,
        deck: DeckId,
        permit: HoldingAccess<DeckPermit>,
        rights: Rights,
    ) -> Result<ProjectRequest, Error> {
        let request = ProjectRequest::new(memo, deck, permit, rights)?;
        self.state.acquire(|state| {
            state.project_position(&request)?;
            Ok(request)
        })?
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

impl View {
    fn adopt<'turn, N: Native<'turn>>(
        input: &grip::Hint,
        id: ViewId,
        audience: Audience,
        qualification: &'static Qualification,
        target: Destination<'_>,
        native: N,
        held: &mut TurnAccess<'turn>,
    ) -> Result<Self, Error> {
        let work = native.check(held, &target, input)?;
        let (permit, span) = target.grants(id.deck(), held, input)?;
        qualification.check_open(held)?;
        if !audience.matches_scope(id.deck(), qualification.id()) {
            return Err(Error::Scope);
        }
        // Matching the two selections also proves that the Palm admits
        // this exact Deck and qualification. The Grip has not moved yet.
        input.check_prepared(held, audience).map_err(Error::Cell)?;
        let span = span
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let deck = permit
            .map(|original| original.prepare_use(held, id.target()))
            .transpose()
            .map_err(Error::Pend)?;
        let (access, audience) = input
            .accept(
                held,
                id.consumer(),
                audience,
                &[span.as_ref(), deck.as_ref()],
            )
            .map_err(Error::Cell)?;
        // The Palm has surrendered the original Grip. All remaining
        // registrations and the provider handoff are infallible.
        let span_grant = span.map(|prepared| prepared.publish(held));
        let deck_grant = deck.map(|prepared| prepared.publish(held));
        // The provider returns the position it actually published. A
        // deferred activation must name a retained native effect. Immediate
        // activation may have one (idle device) or none (fixed root).
        let (local, stage) = match N::install(work, id, held) {
            ControlFlow::Break(slot) => (Some(slot), ViewStage::Installing),
            ControlFlow::Continue(slot) => (slot, ViewStage::Active),
        };
        Ok(Self {
            rights: input.rights(),
            access,
            audience,
            revision: 1,
            deck_grant,
            span_grant,
            memo: id.memo.local().slot(),
            deck: id.deck.slot(),
            memo_links: Neighbours::EMPTY,
            deck_links: Neighbours::EMPTY,
            local,
            qualification,
            stage,
            retirement: None,
        })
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
