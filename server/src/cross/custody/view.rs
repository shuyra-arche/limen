//! Joint Map and Project acceptance with exact native preparation handoff.
use crate::{
    basis::{
        cell::{Audience, UseCandidate},
        nest::{
            CustodyPosition, DeckLocator, DeckPermit, Error, MemoObservation, ProjectRequest,
            Qualification, SpanId, State, ViewId,
            view::{Installation, View},
        },
        pend::{HoldingAccess, Registration},
    },
    utils::{identity::treaty::Slot, sync::treaty::TurnAccess},
};
use limen_treaty::model::NestRange;

fn audience(
    state: &mut State,
    binding: DeckLocator,
    qualification: &'static Qualification,
    input: &UseCandidate,
    pier: Option<Audience>,
) -> Result<Audience, Error> {
    match pier {
        Some(selection) if selection.is_source_selection() => Ok(selection),
        Some(_) => Err(Error::Scope),
        None => state.source_audience(binding.deck(), qualification, input.audience),
    }
}

/// Publish a first address relation. The original native preparation stays
/// with its actual owner until all logical and source checks have succeeded.
/// `check` cannot publish a reachable effect. After access acceptance,
/// `transfer` must only perform its infallible original native handoff.
pub(crate) fn publish_map<'turn, Native>(
    binding: DeckLocator,
    placement: Option<SpanId>,
    range: NestRange,
    input: &UseCandidate,
    qualification: &'static Qualification,
    pier: Option<Audience>,
    permit: Option<HoldingAccess<DeckPermit>>,
    original_span: Option<Registration>,
    custody: CustodyPosition,
    effect: Option<Slot>,
    recoverable: bool,
    held: &mut TurnAccess<'turn>,
    check: impl FnOnce(&mut TurnAccess<'turn>) -> Result<Native, Error>,
    transfer: impl FnOnce(Native, ViewId, &mut TurnAccess<'turn>) -> Installation,
) -> Result<ViewId, Error> {
    qualification.check_open(held)?;
    if let Some(permit) = permit
        && !permit
            .resolve(held)
            .map_err(Error::Pend)?
            .admits_project(binding.deck())
    {
        return Err(Error::Scope);
    }
    let state = held.access(binding.state()).expect("original Nest");
    let position = state.memo_position(binding.deck(), placement, range, recoverable)?;
    let bytes = input.slice().bytes;
    if bytes.length().get() != range.length().get() {
        return Err(Error::Scope);
    }
    let id = state.prepare_memo(binding.deck())?;
    if custody.deck() != binding.deck() {
        return Err(Error::Scope);
    }
    if state.custody_position(binding.deck())? != Some(custody) {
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
    let view = View::adopt(
        input,
        id,
        audience,
        qualification,
        permit,
        span,
        effect,
        held,
        |held| transfer(native, id, held),
    )?;
    held.access(binding.state())
        .expect("original Nest")
        .publish_memo(position, placement, bytes.start(), id, view);
    Ok(id)
}

/// Add one independent view to an unchanged address relation. Span authority
/// and the receiving Deck's Project permission remain separate original
/// registrations. Native-specific geometry and reachability stay in `check`.
pub(crate) fn publish_project<'turn, Native>(
    binding: DeckLocator,
    request: ProjectRequest,
    original: MemoObservation,
    input: &UseCandidate,
    qualification: &'static Qualification,
    pier: Option<Audience>,
    original_span: Option<Registration>,
    custody: CustodyPosition,
    effect: Option<Slot>,
    held: &mut TurnAccess<'turn>,
    check: impl FnOnce(&mut TurnAccess<'turn>) -> Result<Native, Error>,
    transfer: impl FnOnce(Native, ViewId, &mut TurnAccess<'turn>) -> Installation,
) -> Result<ViewId, Error> {
    if request.deck != binding.deck() || custody.deck() != binding.deck() {
        return Err(Error::Scope);
    }
    qualification.check_open(held)?;
    let permit = request.permit.resolve(held).map_err(Error::Pend)?;
    if !permit.admits_project(request.deck) {
        return Err(Error::Scope);
    }
    let state = held.access(binding.state()).expect("original Nest");
    if state.custody_position(binding.deck())? != Some(custody) {
        return Err(Error::Scope);
    }
    let (current, id, span) = state.project_position(request)?;
    if span != original_span || current != original {
        return Err(Error::Busy);
    }
    if input.rights() != request.rights
        || input.slice() != current.target
        || input.physical().length() != metal::model::ByteLength::new(current.range.length().get())
    {
        return Err(Error::Scope);
    }
    let recoverable = state.has_recoverable_contents(current.placement)?;
    let audience = audience(state, binding, qualification, input, pier)?;
    if recoverable {
        let ceiling = binding
            .locator()
            .recovery_ceiling(request.memo, held)?
            .ok_or(Error::Shut)?;
        if !ceiling.covers(request.rights) || !permit.admits_recovery(request.deck) {
            return Err(Error::Scope);
        }
    }
    let native = check(held)?;
    let view = View::adopt(
        input,
        id,
        audience,
        qualification,
        Some(request.permit),
        span,
        effect,
        held,
        |held| transfer(native, id, held),
    )?;
    held.access(binding.state())
        .expect("original Nest")
        .link_view(id, view);
    Ok(id)
}
