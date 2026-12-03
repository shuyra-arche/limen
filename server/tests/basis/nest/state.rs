//! Exercise the original logical Nest and retained Cell without an MMU provider.

use super::*;
use crate::{
    basis::{
        cell::{self, AccessPreparation, AccessRequest, Rights},
        pend::{DirectSlot, HOLDING_TURNS},
    },
    metal::{identity::treaty::Slot, memory::allocator::with_projection_cell},
};
use limen_treaty::model::{ByteLength, ByteOffset, NestAddress};
use std::boxed::Box;

fn resident() -> &'static mut Nest {
    Box::leak(Box::new(
        Nest::new(
            Box::leak(Box::new(SpanStorage::<4>::new())),
            Box::leak(Box::new(MappingStorage::<4>::new())),
            Box::leak(Box::new(ProjectionStorage::<4>::new())),
            Box::leak(Box::new(ContextStorage::<2>::new())),
            Box::leak(Box::new(AssociationStorage::<2>::new())),
        )
        .unwrap(),
    ))
}

fn range(start: u64, length: u64) -> NestRange {
    NestAddress::new(start)
        .range(ByteLength::new(length))
        .unwrap()
}

#[test]
fn rootless_context_and_span_obligations_precede_generation_retirement() {
    let nest = resident();
    let mode = TurnMode::Slow;
    let domain = range(0x1000, 0x8000);
    let management_slot = Box::leak(Box::new(DirectSlot::new()));
    let close = Box::leak(Box::new(NestClose::new()));
    let (id, management, revoker) = nest
        .publish_empty(domain, management_slot, close, mode)
        .unwrap();
    let context_slot = Box::leak(Box::new(DirectSlot::new()));
    let context_close = Box::leak(Box::new(ContextClose::new()));
    let (context, grant, context_revoker) = nest
        .create_empty_context(
            management,
            ContextPublication::new(context_slot, context_close),
            mode,
        )
        .unwrap();
    assert_eq!(nest.inspect_context(grant, mode).unwrap().custody, None);
    assert_eq!(nest.observe_context(context).unwrap().phase, Phase::Open);
    assert_eq!(
        context_close.acknowledge(nest, context, mode),
        Err(Error::Busy)
    );

    let inspect_slot = Box::leak(Box::new(DirectSlot::new()));
    let (inspect, inspect_revoker) = nest
        .derive_context(
            id,
            grant,
            inspect_slot,
            ContextRights::only(ContextOperation::Inspect),
            mode,
        )
        .unwrap();
    assert_eq!(
        nest.shut_context_authorized(inspect, mode),
        Err(Error::Scope)
    );
    assert_eq!(
        nest.inspect_context(inspect, mode).unwrap().phase,
        Phase::Open
    );
    let span_range = range(0x2000, 0x2000);
    let span = nest
        .state
        .acquire(|state| {
            state.check_reservation(span_range).unwrap();
            assert_eq!(state.check_reservation(range(0, 0x2000)), Err(Error::Scope));
            let span = state.spans.reserve(id, span_range).unwrap();
            assert!(matches!(
                state.spans.reserve(id, range(0x3000, 0x2000)),
                Err(Error::Conflict)
            ));
            span
        })
        .unwrap();
    assert_eq!(nest.observe_span(span).unwrap().phase, SpanPhase::Open);

    context_close.shut(nest, context, mode).unwrap();
    nest.retire_empty_context(context).unwrap();
    assert_eq!(nest.observe_context(context), Err(Error::Gone));
    context_close.acknowledge(nest, context, mode).unwrap();
    inspect.release().unwrap();
    grant.release().unwrap();
    inspect_slot
        .reclaim(inspect_revoker.branch_id(), mode)
        .unwrap();
    context_slot
        .reclaim(context_revoker.branch_id(), mode)
        .unwrap();

    close.shut(nest, id, mode).unwrap();
    assert_eq!(nest.advance_retirement(id), Ok(Progress::Pending));
    assert_eq!(close.acknowledge(nest, id, mode), Err(Error::Busy));
    nest.begin_release_span(span).unwrap();
    nest.state
        .acquire(|state| {
            state.check_span_release(span).unwrap();
            state.spans.settle(span).unwrap();
        })
        .unwrap();
    assert_eq!(nest.advance_retirement(id), Ok(Progress::Retired));
    close.acknowledge(nest, id, mode).unwrap();
    management.release().unwrap();
    management_slot.reclaim(revoker.branch_id(), mode).unwrap();
    let (next, _, _) = nest
        .publish_empty(domain, management_slot, close, mode)
        .unwrap();
    assert_ne!(id, next);
    assert_eq!(nest.observe(id), Err(Error::Gone));
    assert_eq!(nest.observe(next).unwrap().phase, Phase::Open);
}

#[test]
fn projection_retains_the_exact_cell_until_the_logical_removal_commit() {
    with_projection_cell(|origin, cell, physical| {
        let nest = resident();
        let mode = TurnMode::Slow;
        let (id, management, _) = nest
            .publish_empty(
                range(0x1000, 0x8000),
                Box::leak(Box::new(DirectSlot::new())),
                Box::leak(Box::new(NestClose::new())),
                mode,
            )
            .unwrap();

        // A logical provider position, not an installed root or a native receipt.
        let receiver = Box::leak(Box::new(DirectSlot::new()));
        let context_close = Box::leak(Box::new(ContextClose::new()));
        let initial = ContextPublication::new(receiver, context_close);
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&nest.state).unwrap();
        initial.plan(&mut plan);
        let (context, permit) = plan
            .acquire(mode, |held| {
                let context = held
                    .access(&nest.state)
                    .unwrap()
                    .prepare_context(id)
                    .unwrap();
                let (permit, _) = initial
                    .publish(held, ContextPermit::fixed_management(context))
                    .unwrap();
                held.access(&nest.state)
                    .unwrap()
                    .publish_context(context, Slot::new(0).unwrap());
                (context, permit)
            })
            .unwrap();

        let qualification = Box::leak(Box::new(Qualification::new()));
        let address = range(0x2000, 0x1000);
        let bytes = ByteOffset::new(0).range(ByteLength::new(0x1000)).unwrap();
        let prepared = Box::leak(Box::new(AccessPreparation::new()));
        let request = AccessRequest::for_admitted(context, qualification.id(), Rights::READ_WRITE);
        let grant = origin.grant(cell, bytes, request, mode).unwrap();
        let access = grant.prepare(prepared, mode).unwrap();
        let input = prepared.discover(access).unwrap();

        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 8 }>::new();
        let mut plan = work.plan();
        plan.insert(&nest.state).unwrap();
        qualification.plan(&mut plan).unwrap();
        input.plan(&mut plan);
        permit.plan(&mut plan).unwrap();
        let projection = plan
            .acquire(mode, |held| {
                let state = held.access(&nest.state).unwrap();
                let position = state
                    .mapping_position(context, Placement::Standalone, address, false)
                    .unwrap();
                let projection = state.prepare_mapping(context).unwrap();
                let custody = state.custody_position(context).unwrap().unwrap();
                let audience = state
                    .source_audience(context, qualification, input.audience)
                    .unwrap();
                let (view, span) = mapping::Projection::adopt(
                    &input,
                    projection,
                    audience,
                    qualification,
                    Some(permit),
                    None,
                    custody,
                    Some(Slot::new(0).unwrap()),
                    held,
                )
                .unwrap();
                held.access(&nest.state).unwrap().publish_mapping(
                    position,
                    projection,
                    Placement::Standalone,
                    address,
                    input.region(),
                    view,
                    span,
                );
                projection
            })
            .unwrap();
        assert_eq!(prepared.observe(), Ok(None));
        assert_eq!(
            nest.observe_projection(projection).unwrap().phase,
            ProjectionPhase::Installing
        );
        assert_eq!(
            nest.mapping_projection_counts(projection.mapping()),
            Ok((1, 1))
        );
        assert_eq!(nest.context_projection(context), Ok(Some(projection)));

        let retirement = Box::leak(Box::new(MappingRetirement::new()));
        nest.unmap_observed(management, projection.mapping(), retirement, mode)
            .unwrap();
        assert_eq!(
            nest.observe_projection(projection).unwrap().phase,
            ProjectionPhase::Removing
        );
        assert_eq!(
            nest.mapping_projection_counts(projection.mapping()),
            Ok((0, 1))
        );
        assert_eq!(retirement.observe(projection.mapping()), Ok(None));
        let mut returned = None;
        assert_eq!(
            unsafe { origin.retire(cell, &mut returned, mode) },
            Err(cell::Error::Access)
        );
        assert!(returned.is_none());

        // Only logical withdrawal of the never-installed test position is
        // exercised here; hardware withdrawal remains the native test's duty.
        let locator = NestLocator::new(nest, id);
        assert_eq!(
            locator.settle_projection(
                projection,
                address,
                Some(Slot::new(1).unwrap()),
                physical,
                Rights::READ_WRITE,
                mode
            ),
            Err(Error::State)
        );
        assert_eq!(
            nest.mapping_projection_counts(projection.mapping()),
            Ok((0, 1))
        );
        assert_eq!(
            locator.settle_projection(
                projection,
                address,
                Some(Slot::new(0).unwrap()),
                physical,
                Rights::READ_WRITE,
                mode
            ),
            Ok(ProjectionProgress::Removed)
        );
        assert_eq!(nest.observe_projection(projection), Err(Error::Gone));
        assert_eq!(nest.context_projection(context), Ok(None));
        let receipt = retirement.observe(projection.mapping()).unwrap().unwrap();
        assert_eq!(receipt.mapping, projection.mapping());
        retirement.acknowledge(receipt).unwrap();
        context_close.shut(nest, context, mode).unwrap();
        nest.state
            .acquire(|state| {
                assert_eq!(state.begin_context_retirement(context), Ok(Phase::Draining));
                state
                    .finish_context_custody(context, Slot::new(0).unwrap())
                    .unwrap();
                state.settle_context(context).unwrap();
            })
            .unwrap();
        context_close.acknowledge(nest, context, mode).unwrap();
    });
}
