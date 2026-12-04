//! Joint Map and Project acceptance with exact native preparation handoff.
use crate::{
    basis::{
        cell::{Audience, PreparedAccess},
        nest::{
            ContextPermit, ContextRef, CustodyPosition, Error, MappingObservation, Placement,
            ProjectRequest, ProjectionId, Qualification, State,
            projection::{Projection, RequesterAudience},
        },
        pend::{HoldingAccess, Registration},
    },
    metal::{identity::treaty::Slot, sync::treaty::TurnAccess},
};
use limen_treaty::model::NestRange;

fn audience(
    state: &mut State,
    binding: ContextRef,
    qualification: &'static Qualification,
    input: &PreparedAccess,
    requester: Option<RequesterAudience>,
) -> Result<Audience, Error> {
    match requester {
        Some(requester) => Ok(requester.into_audience()),
        None => state.source_audience(binding.context(), qualification, input.audience),
    }
}

/// Publish a first address relation. The original native preparation stays
/// with its actual owner until all logical and source checks have succeeded.
/// `check` cannot publish a reachable effect. After access acceptance,
/// `transfer` must only perform its infallible original native handoff.
pub(crate) fn publish_map<'turn, Native>(
    binding: ContextRef,
    placement: Placement,
    range: NestRange,
    input: &PreparedAccess,
    qualification: &'static Qualification,
    requester: Option<RequesterAudience>,
    permit: Option<HoldingAccess<ContextPermit>>,
    original_span: Option<Registration>,
    custody: CustodyPosition,
    effect: Option<Slot>,
    recoverable: bool,
    held: &mut TurnAccess<'turn>,
    check: impl FnOnce(&mut TurnAccess<'turn>) -> Result<Native, Error>,
    transfer: impl FnOnce(Native, ProjectionId, &mut Projection, &mut TurnAccess<'turn>),
) -> Result<ProjectionId, Error> {
    qualification.check_open(held)?;
    if let Some(permit) = permit
        && !permit
            .resolve(held)
            .map_err(Error::Pend)?
            .admits_project(binding.context())
    {
        return Err(Error::Scope);
    }
    let state = held.access(binding.state()).expect("original Nest");
    let position = state.mapping_position(binding.context(), placement, range, recoverable)?;
    let id = state.prepare_mapping(binding.context())?;
    if custody.context() != binding.context() {
        return Err(Error::Scope);
    }
    if state.custody_position(binding.context())? != Some(custody) {
        return Err(Error::Scope);
    }
    let span = match placement {
        Placement::Reserved(span) => state.spans.authorization(span)?,
        Placement::Standalone => None,
    };
    if span != original_span {
        return Err(Error::Busy);
    }
    let audience = audience(state, binding, qualification, input, requester)?;
    let native = check(held)?;
    let (mut projection, span_registration) = Projection::adopt(
        input,
        id,
        audience,
        qualification,
        permit,
        span,
        custody,
        effect,
        held,
    )?;
    transfer(native, id, &mut projection, held);
    held.access(binding.state())
        .expect("original Nest")
        .publish_mapping(
            position,
            id,
            placement,
            range,
            input.region(),
            projection,
            span_registration,
        );
    Ok(id)
}

/// Add one independent view to an unchanged address relation. Span authority
/// and the receiving Context's Project permission remain separate original
/// registrations. Native-specific geometry and reachability stay in `check`.
pub(crate) fn publish_project<'turn, Native>(
    binding: ContextRef,
    request: ProjectRequest,
    original: MappingObservation,
    input: &PreparedAccess,
    qualification: &'static Qualification,
    requester: Option<RequesterAudience>,
    original_span: Option<Registration>,
    custody: CustodyPosition,
    effect: Option<Slot>,
    held: &mut TurnAccess<'turn>,
    check: impl FnOnce(&mut TurnAccess<'turn>) -> Result<Native, Error>,
    transfer: impl FnOnce(Native, ProjectionId, &mut Projection, &mut TurnAccess<'turn>),
) -> Result<ProjectionId, Error> {
    if request.context != binding.context() || custody.context() != binding.context() {
        return Err(Error::Scope);
    }
    qualification.check_open(held)?;
    let permit = request.permit.resolve(held).map_err(Error::Pend)?;
    if !permit.admits_project(request.context) {
        return Err(Error::Scope);
    }
    let state = held.access(binding.state()).expect("original Nest");
    if state.custody_position(binding.context())? != Some(custody) {
        return Err(Error::Scope);
    }
    let (current, id, span) = state.project_position(request)?;
    if span != original_span || current != original {
        return Err(Error::Busy);
    }
    if input.rights() != request.rights
        || input.region() != current.target
        || input.physical().length() != current.range.length()
    {
        return Err(Error::Scope);
    }
    let recovery = state.placement_source(current.placement)?;
    let audience = audience(state, binding, qualification, input, requester)?;
    if let Some(recovery) = recovery {
        if !binding
            .locator()
            .recovery_content(request.mapping, recovery.source, held)?
        {
            return Err(Error::Shut);
        }
        if !recovery.ceiling.covers(request.rights) || !permit.admits_recovery(request.context) {
            return Err(Error::Scope);
        }
    }
    let native = check(held)?;
    let (mut projection, span_registration) = Projection::adopt(
        input,
        id,
        audience,
        qualification,
        Some(request.permit),
        span,
        custody,
        effect,
        held,
    )?;
    transfer(native, id, &mut projection, held);
    held.access(binding.state())
        .expect("original Nest")
        .link_projection(id, projection, span_registration);
    Ok(id)
}
