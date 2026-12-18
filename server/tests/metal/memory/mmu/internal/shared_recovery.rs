//! Real recovery publication, readiness and withdrawal under shared Cell Pend.
use super::*;
use limen_server::basis::{
    cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
    cell::{CellObject, CellPermit, CellReturn, UseRequest},
    nest::{
        self, DeckPermit, NestReserve, NestStorage, RecoveryAddress, RecoveryDecision,
        RecoveryInput,
    },
};

static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static RETURN: CellReturn = CellReturn::new();
static REQUEST: CareRequest = CareRequest::new();

// Carry only the actual retained publication and content decision between
// phases. Debug guests need not keep construction, projection and retirement
// temporaries in one active stack frame.
struct Resident {
    home: CageOwner,
    object: Published<CellObject>,
    held: HeldAt,
    cell: CellId,
    allocation: AllocationId,
    publication: Publication,
    decision: flat::Decision,
    backing_after: UseId,
}

#[inline(never)]
pub(super) unsafe fn check(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<DeckPermit>,
    #[cfg(target_arch = "riscv64")] peer: (nest::DeckId, pend::HoldingAccess<DeckPermit>),
    reserve: pend::HoldingAccess<NestReserve>,
    window: &flat::RecoveryWindow,
    fill: &recovery_fill::Fill<'_>,
    release: RecoveryHolding,
    successor: RecoveryHolding,
    address: u64,
    load: &impl Fn(u64) -> u64,
) -> UseId {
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
    let input = CareSlice {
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
            limen_server::utils::sync::treaty::TurnAcquireError::Busy
        ))
    );
    assert!((0..16).any(|_| unsafe { receiver.advance_revocation(&sweep, Fast) }.unwrap()));
    assert_eq!(COPY.receipt(accesses), Ok(Some(CareOutcome::Completed)));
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
            Ok(CarePhase::Quiescent {
                after: Some(access)
            })
        );
    }
    let boundary = Boundary {
        held,
        maintenance: round,
        after: Some(accesses[1]),
    };
    let version = NonZeroU64::new(1).unwrap();
    let restored = confirm(
        flat,
        &fill.authority,
        Spec {
            boundary,
            action: Action::Restore(version),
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
    maintenance_done(boundary, ticket, CareResult::Opened);
    let restored_decision = flat
        .inspect_content(&fill.authority, restored.decision, Fast)
        .unwrap();
    let DecisionState::Restored(publication) = restored_decision.state else {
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
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<DeckPermit>,
    #[cfg(target_arch = "riscv64")] peer: (nest::DeckId, pend::HoldingAccess<DeckPermit>),
    reserve: pend::HoldingAccess<NestReserve>,
    window: &flat::RecoveryWindow,
    fill: &recovery_fill::Fill<'_>,
    original: &Resident,
    address: u64,
    load: &impl Fn(u64) -> u64,
) {
    let supply = fill.cell_supply;
    static GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
    static WIDE: HoldingSlot<CellPermit> = HoldingSlot::new();
    static INPUT: UseReceiver = UseReceiver::new();
    static OBSERVE: UseReceiver = UseReceiver::new();

    let flat = fill.flat;
    let object = &original.object;
    let held = original.held;
    let publication = original.publication;
    let domain = range(address, address + 2 * PAGE);
    let target = address + PAGE;
    let bytes = fill.bytes;
    let qualification = owner.qualification().id();
    let deck = owner.deck();
    let read = UseRequest::for_admitted(deck, qualification, Rights::READ);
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
    let span = owner
        .reserve_span(limen_server::basis::nest::logical_range(domain))
        .unwrap();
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
        unsafe { owner.advance_view(inline, Fast) },
        Ok(ViewProgress::Active)
    );
    assert_eq!(load(target + 8), INITIAL_WORD);
    owner.nest().unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(inline, Fast) },
        Ok(ViewProgress::Removed)
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();

    let ordinary = span;
    let locator = nest.locate(deck.nest());
    assert_eq!(locator.recovery_source_at(0), Ok(None));
    assert_eq!(flat.recovery_span(), Ok(None));
    let span = owner
        .reserve_recoverable_span(
            limen_server::basis::nest::logical_range(domain),
            reserve,
            window,
            Rights::READ_WRITE,
            Fast,
        )
        .unwrap();
    assert_ne!(span, ordinary);
    let bound = locator.recovery_source_at(0).unwrap().unwrap();
    assert_eq!(bound.span, span);
    assert_eq!(bound.flat, flat.id());
    assert_eq!(bound.ceiling, Rights::READ_WRITE);
    assert_eq!(flat.recovery_span(), Ok(Some(span)));
    assert_eq!(locator.recovery_source_at(1), Err(nest::Error::Capacity));
    let terms = RecoveryAddress {
        deck,
        span,
        address: limen_server::basis::nest::logical_address(InternalAddress::new(target + 8)),
        access: Rights::READ,
    };
    let first = nest.request_recovery(terms, pager, Fast).unwrap();
    let input = RecoveryInput {
        held,
        publication,
        access: prepare(&INPUT, grant, read),
    };
    let stale = RecoveryInput {
        publication: Publication {
            version: NonZeroU64::new(2).unwrap(),
            ..publication
        },
        ..input
    };
    assert!(unsafe { owner.publish_recovery(first, stale, &INPUT, pager, Fast) }.is_err());
    assert_eq!(nest.recovery_decision(first), Ok(RecoveryDecision::Waiting));
    assert_eq!(INPUT.observe(), Ok(Some(input.access)));
    let projected_view =
        unsafe { owner.publish_recovery(first, input, &INPUT, pager, Fast) }.unwrap();
    assert!(!nest.recovery_ready(first, Fast).unwrap());
    // The Deck survived the previous Memo. Its old cursor must not
    // follow the new head, even at the same logical address.
    assert_eq!(nest.deck_view(deck), Ok(Some(projected_view)));
    assert_eq!(
        nest.next_deck_view(deck, Some(inline)),
        Err(nest::Error::Gone)
    );
    assert_eq!(nest.observe_view(inline), Err(nest::Error::Gone));
    assert_eq!(
        nest.next_memo_view(projected_view.memo(), Some(inline)),
        Err(nest::Error::Scope)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Active)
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
        Ok(projected_view)
    );
    assert_eq!(OBSERVE.observe(), Ok(Some(observation.access)));
    assert!(nest.recovery_ready(second, Fast).unwrap());
    OBSERVE.cancel(observation.access, Fast).unwrap();

    #[cfg(target_arch = "riscv64")]
    {
        use super::super::super::internal_view as remote;
        static PEER_GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
        static PEER_ACCESS: UseReceiver = UseReceiver::new();
        let (deck, permit) = peer;
        let read = UseRequest::for_admitted(deck, qualification, Rights::READ);
        let (peer, revoke) = object
            .issue_access(RootSupply::new(supply, &PEER_GRANT), bytes, read, Fast)
            .unwrap();
        let attempt = nest
            .request_recovery(RecoveryAddress { deck, ..terms }, permit, Fast)
            .unwrap();
        let offered = RecoveryInput {
            access: prepare(&PEER_ACCESS, peer, read),
            ..input
        };
        // A different Deck cannot project a later version into this same
        // Memo. Refusal must leave the incoming Use and request untouched.
        assert_eq!(
            remote::publish(
                deck,
                attempt,
                RecoveryInput {
                    publication: stale.publication,
                    ..offered
                },
                &PEER_ACCESS,
                permit,
            ),
            Err(nest::Error::Conflict)
        );
        assert_eq!(
            nest.recovery_decision(attempt),
            Ok(RecoveryDecision::Waiting)
        );
        assert_eq!(PEER_ACCESS.observe(), Ok(Some(offered.access)));
        let view = remote::publish(deck, attempt, offered, &PEER_ACCESS, permit).unwrap();
        assert_eq!(view.memo(), projected_view.memo());
        assert_ne!(view, projected_view);
        assert_eq!(nest.deck_view(deck), Ok(Some(view)));
        assert_eq!(
            nest.next_deck_view(deck, Some(projected_view)),
            Err(nest::Error::Scope)
        );
        let memo = view.memo();
        assert_eq!(nest.next_memo_view(memo, None), Ok(Some(projected_view)));
        assert_eq!(
            nest.next_memo_view(memo, Some(projected_view)),
            Ok(Some(view))
        );
        remote::advance(view, ViewProgress::Active);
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
        remote::advance(view, ViewProgress::Removed);
        assert_eq!(
            nest.next_deck_view(deck, Some(view)),
            Err(nest::Error::Gone)
        );
        assert_eq!(
            nest.next_memo_view(memo, Some(view)),
            Err(nest::Error::Gone)
        );
        assert_eq!(nest.next_memo_view(memo, Some(projected_view)), Ok(None));
        assert_eq!(
            nest.deck_view(projected_view.deck()),
            Ok(Some(projected_view))
        );
        cell_authority::root(supply, object, peer.pend_id())
            .reclaim(Fast)
            .unwrap();
        assert!(nest.recovery_ready(first, Fast).unwrap());
        let receipt = RecoveryDecision::Published {
            input: offered,
            view,
            revision: 1,
        };
        assert_eq!(nest.recovery_decision(attempt), Ok(receipt));
        // The two projections share a Memo, but not a Deck or View.
        assert_eq!(
            nest.acknowledge_recovery(
                attempt,
                RecoveryDecision::Published {
                    input: offered,
                    view: projected_view,
                    revision: 1,
                }
            ),
            Err(nest::Error::State)
        );
        assert_eq!(nest.recovery_decision(attempt), Ok(receipt));
        nest.acknowledge_recovery(attempt, receipt).unwrap();
    }

    // The accepted physical use changes only at native Protect completion.
    let writable = UseRequest::for_admitted(deck, qualification, Rights::READ_WRITE);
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
            projected_view,
            1,
            Rights::READ_WRITE,
            Some((&INPUT, next)),
            Fast,
        ),
        Ok(2)
    );
    assert!(!nest.recovery_ready(first, Fast).unwrap());
    assert!((0..8).any(
        |_| unsafe { owner.advance_view(projected_view, Fast) }.unwrap() == ViewProgress::Active
    ));
    cell_authority::root(supply, object, grant.pend_id())
        .reclaim(Fast)
        .unwrap();

    // An old successful request is historical evidence, not current Ready.
    assert!(!nest.recovery_ready(first, Fast).unwrap());
    assert_eq!(
        unsafe { owner.publish_recovery(first, input, &INPUT, pager, Fast) },
        Ok(projected_view)
    );
    // Acknowledge the creating request and reuse its supply while the
    // original Memo and a later reader still retain the same content.
    nest.acknowledge_recovery(
        first,
        RecoveryDecision::Published {
            input,
            view: projected_view,
            revision: 1,
        },
    )
    .unwrap();
    assert_eq!(nest.recovery_decision(first), Err(nest::Error::Gone));
    let last = nest.request_recovery(terms, pager, Fast).unwrap();
    let current = RecoveryInput {
        access: prepare(&OBSERVE, wide, writable),
        ..input
    };
    // The creating request has already been forgotten. An equal page
    // offset on a different Flat and an invented version both conflict
    // with the surviving View, even after native Protect completed.
    let mut foreign = fill.backing.held;
    foreign.start = held.start;
    for wrong in [
        RecoveryInput {
            held: foreign,
            ..current
        },
        RecoveryInput {
            publication: stale.publication,
            ..current
        },
    ] {
        assert_eq!(
            unsafe { owner.publish_recovery(last, wrong, &OBSERVE, pager, Fast) },
            Err(nest::Error::Conflict)
        );
        assert_eq!(nest.recovery_decision(last), Ok(RecoveryDecision::Waiting));
        assert_eq!(OBSERVE.observe(), Ok(Some(current.access)));
        assert_eq!(
            nest.observe_view(projected_view).unwrap().phase(),
            nest::ViewPhase::Active
        );
    }
    assert_eq!(
        unsafe { owner.publish_recovery(last, current, &OBSERVE, pager, Fast) },
        Ok(projected_view)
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
        nest.observe_view(projected_view).unwrap().phase(),
        nest::ViewPhase::Removing
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    cell_authority::root(supply, object, wide.pend_id())
        .reclaim(Fast)
        .unwrap();
    for (attempt, input, revision) in [(second, observation, 1), (last, current, 2)] {
        // Both original results outlive the View, including the revision
        // observed on each side of Protect.
        let receipt = RecoveryDecision::Published {
            input,
            view: projected_view,
            revision,
        };
        assert_eq!(nest.recovery_decision(attempt), Ok(receipt));
        assert_eq!(
            nest.acknowledge_recovery(
                attempt,
                RecoveryDecision::Published {
                    input,
                    view: projected_view,
                    revision: 3 - revision,
                }
            ),
            Err(nest::Error::State)
        );
        for wrong in [
            RecoveryInput {
                held: foreign,
                ..input
            },
            RecoveryInput {
                publication: stale.publication,
                ..input
            },
            RecoveryInput {
                access: if attempt == second {
                    current.access
                } else {
                    observation.access
                },
                ..input
            },
        ] {
            assert_ne!(wrong, input);
            assert_eq!(
                nest.acknowledge_recovery(
                    attempt,
                    RecoveryDecision::Published {
                        input: wrong,
                        view: projected_view,
                        revision
                    },
                ),
                Err(nest::Error::State)
            );
            assert_eq!(nest.recovery_decision(attempt), Ok(receipt));
        }
        nest.acknowledge_recovery(attempt, receipt).unwrap();
    }
    owner.nest().begin_release_span(span).unwrap();
    assert_eq!(locator.recovery_source_at(0), Ok(Some(bound)));
    assert_eq!(flat.recovery_span(), Ok(Some(span)));
    owner.finish_release_span(span).unwrap();
    assert_eq!(locator.recovery_source_at(0), Ok(None));
    assert_eq!(flat.recovery_span(), Ok(None));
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
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    let boundary = Boundary {
        held,
        maintenance: round,
        after: None,
    };
    let preserved = confirm(
        flat,
        &fill.authority,
        Spec {
            boundary,
            action: Action::Preserve(version),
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
    maintenance_done(boundary, ticket, CareResult::Released);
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
