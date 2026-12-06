//! Real recovery publication, readiness and withdrawal under shared Cell Pend.
use super::*;
use limen_server::basis::{
    cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
    cell::{AccessRequest, CellObject, CellPermit, CellReturn},
    nest::{
        self, ContextPermit, Nest, NestReserve, RecoveryAddress, RecoveryDecision, RecoveryInput,
    },
};

static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static RETURN: CellReturn = CellReturn::new();
static REQUEST: MaintenanceRequest = MaintenanceRequest::new();

// Carry only the actual retained publication and content decision between
// phases. Debug guests need not keep construction, projection and retirement
// temporaries in one active stack frame.
struct Resident {
    home: CageOwner,
    object: Published<CellObject>,
    held: HeldAt,
    cell: CellId,
    allocation: AllocationId,
    publication: ContentPublication,
    decision: flat::ContentDecision,
    backing_after: AccessId,
}

#[inline(never)]
pub(super) unsafe fn check(
    nest: &'static Nest,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<ContextPermit>,
    #[cfg(target_arch = "riscv64")] peer: (nest::ContextId, pend::HoldingAccess<ContextPermit>),
    reserve: pend::HoldingAccess<NestReserve>,
    window: &flat::RecoveryWindow<'_>,
    fill: &recovery_fill::Fill<'_>,
    release: RecoveryHolding,
    successor: RecoveryHolding,
    address: u64,
    load: &impl Fn(u64) -> u64,
) -> AccessId {
    let before = fill.allowance.balance().unwrap();
    let original = unsafe { restore(fill) };
    let backing_after = original.backing_after;
    unsafe {
        exercise(
            nest,
            owner,
            pager,
            #[cfg(target_arch = "riscv64")]
            peer,
            reserve,
            window,
            fill,
            &original,
            address,
            load,
        )
    };
    unsafe { retire(fill, original, release, successor) };
    assert_eq!(fill.allowance.balance(), Ok(before));
    write(
        "PASS shared-recovery original-publication=1 copy=1 observe-retains-preparation=1 protection=1 revoked-ready=1 refund=1\n",
    );
    backing_after
}

#[inline(never)]
unsafe fn restore(fill: &recovery_fill::Fill<'_>) -> Resident {
    let supply = fill.cell_supply;
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static HOME: CageStorage = CageStorage::new();
    static FILL_GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();

    let flat = fill.flat;
    let (spending, closing, allocation, material) = unsafe {
        candidate_input(
            &SPEND,
            &ALLOCATION,
            fill.allowance,
            fill.candidate_ram,
            fill.mapped,
        )
    };
    let home = HOME.create().unwrap();
    let (object, (held, round, ticket)) = flat
        .create_shared_candidate(
            fill.page,
            home.directory(),
            &OBJECT,
            &RETURN,
            fill.candidate_cell_slot,
            spending,
            material,
            &fill.candidate_hold,
            &fill.authority,
            &fill.current,
            fill.settlement_release.reference(),
            &REQUEST,
            Fast,
        )
        .unwrap_or_else(|(_, error)| panic!("original shared Candidate: {error:?}"));
    closing.revoke().unwrap();
    spending.release().unwrap();
    let original = flat.inspect(held.start).unwrap().unwrap();
    assert_eq!(original.held, held);
    let cell = original.cell;
    assert_eq!(RETURN.reservation(), Ok(Some(cell)));
    // The candidate has never had an ordinary Open aperture. Its original
    // publisher can issue only the exact round/receiver maintenance grant.
    let (physical, revoke) = object
        .issue_access(
            RootSupply::new(supply, &FILL_GRANT),
            fill.bytes,
            COPY.access_request(round, Rights::WRITE),
            Fast,
        )
        .unwrap();
    let input = MaintenanceSlice {
        held,
        round,
        after: None,
        control: fill.control,
        authority: physical,
        range: fill.bytes,
    };
    let accesses = fill
        .stage
        .prepare_copy(fill.backing, flat, input, &COPY, Fast)
        .unwrap();
    fill.stage
        .accept_copy(
            flat,
            accesses,
            [fill.backing.control, fill.control],
            &COPY,
            Fast,
        )
        .unwrap();
    physical.release().unwrap();
    let sweep = revoke.revoke().unwrap();
    assert!(
        cell_authority::root(supply, &object, physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    let receiver = flat
        .maintenance_receiver(held, round, accesses[1], Fast)
        .unwrap();
    assert_eq!(
        receiver.recover(accesses[1], Fast),
        Err(flat::Error::Acquire(
            limen_server::metal::sync::treaty::TurnAcquireError::Busy
        ))
    );
    assert!((0..16).any(|_| unsafe { receiver.advance_revocation(&sweep, Fast) }.unwrap()));
    assert_eq!(
        COPY.receipt(accesses),
        Ok(Some(MaintenanceOutcome::Completed))
    );
    COPY.acknowledge(accesses).unwrap();
    cell_authority::root(supply, &object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    for (flat, held, round, access) in [
        (
            fill.stage,
            fill.backing.held,
            fill.backing.round,
            accesses[0],
        ),
        (flat, held, round, accesses[1]),
    ] {
        assert_eq!(
            unsafe { flat.advance_maintenance(held, round, Fast) },
            Ok(MaintenancePhase::Quiescent {
                after: Some(access)
            })
        );
    }
    let boundary = ContentBoundary {
        held,
        maintenance: round,
        after: Some(accesses[1]),
    };
    let version = NonZeroU64::new(1).unwrap();
    let restored = confirm(
        flat,
        &fill.authority,
        ContentSpec {
            boundary,
            action: ContentAction::Restore(version),
        },
        4,
        fill.evidence_supply,
    );
    flat.open_content(
        boundary,
        ticket,
        &fill.current,
        restored.decision,
        &restored.evidence,
        Fast,
    )
    .unwrap();
    maintenance_done(boundary, ticket, MaintenanceResult::Opened);
    let restored_decision = flat
        .inspect_content(&fill.authority, restored.decision, Fast)
        .unwrap();
    let ContentState::Restored(publication) = restored_decision.state else {
        panic!("original restored Resident");
    };
    restored.release();
    Resident {
        home,
        object,
        held,
        cell,
        allocation,
        publication,
        decision: restored_decision,
        backing_after: accesses[0],
    }
}

#[inline(never)]
unsafe fn exercise(
    nest: &'static Nest,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<ContextPermit>,
    #[cfg(target_arch = "riscv64")] peer: (nest::ContextId, pend::HoldingAccess<ContextPermit>),
    reserve: pend::HoldingAccess<NestReserve>,
    window: &flat::RecoveryWindow<'_>,
    fill: &recovery_fill::Fill<'_>,
    original: &Resident,
    address: u64,
    load: &impl Fn(u64) -> u64,
) {
    let supply = fill.cell_supply;
    static GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
    static WIDE: HoldingSlot<CellPermit> = HoldingSlot::new();
    static INPUT: AccessPreparation = AccessPreparation::new();
    static OBSERVE: AccessPreparation = AccessPreparation::new();

    let flat = fill.flat;
    let object = &original.object;
    let held = original.held;
    let publication = original.publication;
    let domain = range(address, address + 2 * PAGE);
    let target = address + PAGE;
    let bytes = fill.bytes;
    let qualification = owner.qualification().id();
    let context = owner.context();
    let read = AccessRequest::for_admitted(context, qualification, Rights::READ);
    let (grant, _) = object
        .issue_access(RootSupply::new(supply, &GRANT), bytes, read, Fast)
        .unwrap();
    let prepare = |receiver, holding, request| {
        flat.select_recoverable_shared(
            held,
            publication,
            &fill.select,
            holding,
            bytes,
            request,
            receiver,
            Fast,
        )
        .unwrap()
    };

    // Ordinary source-bound Map also joins the shared physical preparation.
    let span = owner.reserve_span(domain.into()).unwrap();
    let access = prepare(&INPUT, grant, read);
    let inline = unsafe {
        owner.map_resident(
            span,
            InternalAddress::new(target),
            &INPUT,
            access,
            &window.page(held, publication),
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    assert_eq!(load(target + 8), INITIAL_WORD);
    owner.nest().unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();

    let span = owner
        .reserve_recoverable_span(domain.into(), reserve, window, Rights::READ_WRITE, Fast)
        .unwrap();
    let terms = RecoveryAddress {
        context,
        span,
        address: InternalAddress::new(target + 8).into(),
        access: Rights::READ,
    };
    let first = nest.request_recovery(terms, pager, Fast).unwrap();
    let input = RecoveryInput {
        held,
        publication,
        access: prepare(&INPUT, grant, read),
    };
    let stale = RecoveryInput {
        publication: ContentPublication {
            version: NonZeroU64::new(2).unwrap(),
            ..publication
        },
        ..input
    };
    assert!(unsafe { owner.publish_recovery(first, stale, &INPUT, pager, Fast) }.is_err());
    assert_eq!(nest.recovery_decision(first), Ok(RecoveryDecision::Waiting));
    assert_eq!(INPUT.observe(), Ok(Some(input.access)));
    let projection = unsafe { owner.publish_recovery(first, input, &INPUT, pager, Fast) }.unwrap();
    assert!(!nest.recovery_ready(first, Fast).unwrap());
    assert_eq!(
        unsafe { owner.advance_projection(projection, Fast) },
        Ok(ProjectionProgress::Active)
    );
    assert!(nest.recovery_ready(first, Fast).unwrap());
    assert_eq!(load(target + 8), INITIAL_WORD);

    let second = nest.request_recovery(terms, pager, Fast).unwrap();
    let observation = RecoveryInput {
        access: prepare(&OBSERVE, grant, read),
        ..input
    };
    assert_eq!(
        unsafe { owner.publish_recovery(second, observation, &OBSERVE, pager, Fast) },
        Ok(projection)
    );
    assert_eq!(OBSERVE.observe(), Ok(Some(observation.access)));
    assert!(nest.recovery_ready(second, Fast).unwrap());
    OBSERVE.cancel(observation.access, Fast).unwrap();

    #[cfg(target_arch = "riscv64")]
    {
        use super::super::super::projections as remote;
        static PEER_GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
        static PEER_ACCESS: AccessPreparation = AccessPreparation::new();
        let (context, permit) = peer;
        let read = AccessRequest::for_admitted(context, qualification, Rights::READ);
        let (peer, revoke) = object
            .issue_access(RootSupply::new(supply, &PEER_GRANT), bytes, read, Fast)
            .unwrap();
        let attempt = nest
            .request_recovery(RecoveryAddress { context, ..terms }, permit, Fast)
            .unwrap();
        let offered = RecoveryInput {
            access: prepare(&PEER_ACCESS, peer, read),
            ..input
        };
        let view = remote::publish(context, attempt, offered, &PEER_ACCESS, permit).unwrap();
        assert_eq!(view.mapping(), projection.mapping());
        assert_ne!(view, projection);
        remote::advance(view, ProjectionProgress::Active);
        assert!(nest.recovery_ready(attempt, Fast).unwrap());
        remote::read_word(target + 8, INITIAL_WORD);
        peer.release().unwrap();
        assert!(
            cell_authority::root(supply, object, peer.pend_id())
                .reclaim(Fast)
                .is_err()
        );
        revoke.revoke().unwrap();
        assert!(!nest.recovery_ready(attempt, Fast).unwrap());
        remote::advance(view, ProjectionProgress::Removed);
        cell_authority::root(supply, object, peer.pend_id())
            .reclaim(Fast)
            .unwrap();
        assert!(nest.recovery_ready(first, Fast).unwrap());
        nest.acknowledge_recovery(
            attempt,
            RecoveryDecision::Published {
                input: offered,
                projection: view,
                revision: 1,
            },
        )
        .unwrap();
    }

    // The accepted physical use changes only at native Protect completion.
    let writable = AccessRequest::for_admitted(context, qualification, Rights::READ_WRITE);
    let (wide, revoke) = object
        .issue_access(RootSupply::new(supply, &WIDE), bytes, writable, Fast)
        .unwrap();
    let next = prepare(&INPUT, wide, writable);
    grant.release().unwrap();
    assert!(
        cell_authority::root(supply, object, grant.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    assert_eq!(
        owner.begin_protect(
            projection,
            1,
            Rights::READ_WRITE,
            Some((&INPUT, next)),
            Fast,
        ),
        Ok(2)
    );
    assert!(!nest.recovery_ready(first, Fast).unwrap());
    assert!((0..8).any(
        |_| unsafe { owner.advance_projection(projection, Fast) }.unwrap()
            == ProjectionProgress::Active
    ));
    cell_authority::root(supply, object, grant.pend_id())
        .reclaim(Fast)
        .unwrap();

    // An old successful request is historical evidence, not current Ready.
    assert!(!nest.recovery_ready(first, Fast).unwrap());
    assert_eq!(
        unsafe { owner.publish_recovery(first, input, &INPUT, pager, Fast) },
        Ok(projection)
    );
    let last = nest.request_recovery(terms, pager, Fast).unwrap();
    let current = RecoveryInput {
        access: prepare(&OBSERVE, wide, writable),
        ..input
    };
    assert_eq!(
        unsafe { owner.publish_recovery(last, current, &OBSERVE, pager, Fast) },
        Ok(projection)
    );
    assert_eq!(OBSERVE.observe(), Ok(Some(current.access)));
    OBSERVE.cancel(current.access, Fast).unwrap();
    assert!(nest.recovery_ready(last, Fast).unwrap());
    wide.release().unwrap();
    assert!(
        cell_authority::root(supply, object, wide.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    revoke.revoke().unwrap();
    assert!(!nest.recovery_ready(last, Fast).unwrap());
    assert_eq!(
        nest.observe_projection(projection).unwrap().phase,
        nest::ProjectionPhase::Removing
    );
    assert_eq!(
        unsafe { owner.advance_projection(projection, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    cell_authority::root(supply, object, wide.pend_id())
        .reclaim(Fast)
        .unwrap();
    for (attempt, input, revision) in [
        (first, input, 1),
        (second, observation, 1),
        (last, current, 2),
    ] {
        nest.acknowledge_recovery(
            attempt,
            RecoveryDecision::Published {
                input,
                projection,
                revision,
            },
        )
        .unwrap();
    }
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
}

#[inline(never)]
unsafe fn retire(
    fill: &recovery_fill::Fill<'_>,
    original: Resident,
    release: RecoveryHolding,
    successor: RecoveryHolding,
) {
    let Resident {
        home,
        object,
        held,
        cell,
        allocation,
        publication,
        decision: restored_decision,
        ..
    } = original;
    let flat = fill.flat;
    let version = publication.version;
    // Original Root metadata may retire before the Resident's final
    // independent Preserve and physical refund.
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let ticket = flat
        .prepare_resident_maintenance(held, &fill.current, successor.reference(), &REQUEST, Fast)
        .unwrap();
    flat.accept_resident_maintenance(held, ticket, &successor, Fast)
        .unwrap();
    let round = flat
        .begin_resident_maintenance(held, ticket, &fill.current, Fast)
        .unwrap();
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(MaintenancePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(MaintenancePhase::Quiescent { after: None })
    );
    let boundary = ContentBoundary {
        held,
        maintenance: round,
        after: None,
    };
    let preserved = confirm(
        flat,
        &fill.authority,
        ContentSpec {
            boundary,
            action: ContentAction::Preserve(version),
        },
        5,
        fill.evidence_supply,
    );
    flat.release_content(
        boundary,
        ticket,
        &fill.current,
        &release,
        preserved.decision,
        &preserved.evidence,
        Fast,
    )
    .unwrap();
    maintenance_done(boundary, ticket, MaintenanceResult::Released);
    let history = flat
        .inspect_content(&fill.authority, preserved.decision, Fast)
        .unwrap();
    flat.acknowledge_content(&fill.authority, history, Fast)
        .unwrap();
    flat.acknowledge_content(&fill.authority, restored_decision, Fast)
        .unwrap();
    preserved.release();
    assert_eq!(flat.inspect(fill.page), Ok(None));
    assert_eq!(RETURN.observe(), Ok(Some(cell)));
    let mut retired = None;
    unsafe {
        custody
            .placed_return()
            .unwrap()
            .retire(cell, &mut retired, Fast)
    }
    .unwrap();
    let mut receipt = None;
    unsafe { retired.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let original = receipt.finish(Fast).unwrap();
    assert_eq!(original.allocation, allocation);
    assert_eq!(original.physical, fill.candidate_ram);
    receipt.acknowledge().unwrap();
}
