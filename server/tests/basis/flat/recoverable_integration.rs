use core::num::{NonZeroU64, NonZeroUsize};

use limen_treaty::model::{ByteOffset, ByteRange, PageCount, PageOffset, PageRange, PageSize};

use super::{Box, Fast, PAGE, begin_return, flat_retirement, flat_slot, one_cell_page, source};
use crate::{
    basis::{
        cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        cell::{
            AccessPreparation, AccessRequest, AccessStorage, CellObject, CellPermit, CellReturn,
            CellSlot, Error as CellError, MaintenancePhase, Rights, direct::ByteRequest,
        },
        flat::{
            self, ContentAction, ContentBoundary, ContentConfirmation, ContentConfirmationReceipt,
            ContentEvidence, ContentEvidenceIssue, ContentEvidenceReceiver,
            ContentHistoryDiscovery, ContentSpec, ContentState, ContentStorage, Flat, FlatDelete,
            FlatPermit, FlatRight, RECOVERY_ROLE_COUNT, RecoveryHolding, RecoveryIssue,
            RecoveryReceiver,
        },
        flat::{
            HoldingOperation, HoldingRequest, MaintenanceRequest, MaintenanceRequestState,
            MaintenanceResult, MaintenanceZero,
        },
        pend::{self, HoldingSlot, RootSupply},
    },
    metal::{memory::allocator::treaty::AllocationId, processor::executor::local},
};

fn create_recoverable() -> (Flat, FlatDelete, [RecoveryHolding; RECOVERY_ROLE_COUNT - 1]) {
    let retirement = flat_retirement();
    let delete = retirement.claim_recoverable().unwrap();
    let storage = Box::leak(Box::new(ContentStorage::<2>::new()));
    let slot = flat_slot::<2>();
    let (home, object) =
        crate::basis::flat::FlatSlot::recovery_home::<{ RECOVERY_ROLE_COUNT + 4 }>();
    let prepared = slot
        .prepare_recoverable(
            home.directory(),
            object,
            PageCount::new(2),
            PageSize::new(PAGE).unwrap(),
            false,
            storage,
        )
        .unwrap_or_else(|(error, _)| panic!("prepare exact Recoverable Flat: {error:?}"));
    let funding = Box::leak(Box::new(crate::metal::memory::allocator::fund_pend_pool()));
    let issuer = Box::leak(Box::new(RecoveryIssue::new()))
        .claim(funding.supply)
        .unwrap();
    let offer = prepared.offer(&issuer).unwrap();
    let delete_position = RECOVERY_ROLE_COUNT - 1;
    let receivers: [_; RECOVERY_ROLE_COUNT - 1] = core::array::from_fn(|_| {
        Box::leak(Box::new(RecoveryReceiver::new()))
            .claim()
            .unwrap()
    });
    let accepted = core::array::from_fn(|position| {
        let (target, permit) = offer.terms(position).unwrap();
        if position == delete_position {
            delete.consent(offer, target, permit, Fast).unwrap()
        } else {
            receivers[position]
                .consent(offer, position, target, permit, Fast)
                .unwrap()
        }
    });
    let receipts = prepared
        .publish(&issuer, offer, accepted, retirement, Fast)
        .unwrap();
    let (flat, delete) = retirement.resume().unwrap().unwrap();
    let grants = core::array::from_fn(|position| {
        receivers[position]
            .read(receipts[position])
            .unwrap()
            .unwrap()
            .0
    });
    assert_eq!(offer.receipt(), Ok(Some(receipts)));
    (flat, delete, grants)
}

#[test]
fn candidate_starts_closed_and_original_withdrawal_refunds_its_real_page() {
    withdraw_candidate_with_history::<false, false>();
}

#[test]
fn losing_all_content_history_authority_keeps_the_original_flat_shutting() {
    withdraw_candidate_with_history::<true, false>();
}

#[test]
fn cancelled_history_can_be_acknowledged_before_candidate_withdrawal() {
    withdraw_candidate_with_history::<false, true>();
}

fn withdraw_candidate_with_history<const LOSE_HISTORY: bool, const ACK_FIRST: bool>() {
    std::thread::spawn(|| {
        local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
        let (_, allowance) = source(&mut None, 8 * PAGE);
        let initial_budget = allowance.balance().unwrap();
        let (
            flat,
            delete,
            [
                content,
                _,
                current,
                _,
                _,
                settlement_release,
                _,
                candidate_hold,
                history,
            ],
        ) = create_recoverable();
        let (material, spending, close_spending) = one_cell_page(&allowance);
        let allocation = material.id();
        let physical = material.physical();
        let slot = Box::leak(Box::new(
            CellSlot::for_ordinary(Box::leak(Box::new(AccessStorage::<1>::new()))).unwrap(),
        ));
        let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let position: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
        let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
        let request = Box::leak(Box::new(MaintenanceRequest::new()));
        let page = PageOffset::new(0);
        let (material, denied) = flat
            .create_shared_candidate(
                page,
                home.directory(),
                position,
                returning,
                slot,
                spending,
                material,
                &candidate_hold,
                &content,
                &current,
                current.reference(),
                request,
                Fast,
            )
            .err()
            .unwrap();
        assert!(matches!(
            denied,
            flat::Error::Scope | flat::Error::Pend(pend::Error::Receiver)
        ));
        assert_eq!(material.id(), allocation);
        assert_eq!(material.physical(), physical);
        assert_eq!(returning.reservation(), Ok(None));
        assert_eq!(flat.inspect(page), Ok(None));

        let (published, (held, round, ticket)) = flat
            .create_shared_candidate(
                page,
                home.directory(),
                position,
                returning,
                slot,
                spending,
                material,
                &candidate_hold,
                &content,
                &current,
                settlement_release.reference(),
                request,
                Fast,
            )
            .unwrap_or_else(|(_, error)| panic!("publish exact physical Candidate: {error:?}"));
        close_spending.revoke().unwrap();
        spending.release().unwrap();
        let info = flat.inspect(page).unwrap().unwrap();
        let access = Box::leak(Box::new(AccessPreparation::new()));
        let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
        assert_eq!(info.held, held);
        assert_eq!(info.physical, physical);
        assert_eq!(returning.reservation(), Ok(Some(info.cell)));
        assert_eq!(ticket.observe(), Ok(MaintenanceRequestState::Active(round)));
        assert_eq!(
            flat.maintenance_phase(held, round, Fast),
            Ok(MaintenancePhase::Quiescent { after: None })
        );
        let direct = Box::leak(Box::new(ByteRequest::new()));
        let physical_funding = crate::metal::memory::allocator::fund_pend_pool::<CellPermit>();
        let physical_slot = Box::leak(Box::new(HoldingSlot::new()));
        let byte_request = AccessRequest::for_direct_bytes(direct, Rights::READ);
        assert!(matches!(
            published.issue_access(
                RootSupply::new(physical_funding.supply, physical_slot),
                bytes,
                byte_request,
                Fast
            ),
            Err(CellError::Shut)
        ));
        assert_eq!(access.observe(), Ok(None));
        let (ordinary, issuer, ordinary_delete, ordinary_home, ordinary_position, ordinary_object) =
            flat_slot::<1>()
                .publish_test_owner::<4>(
                    PageCount::new(1),
                    PageSize::new(PAGE).unwrap(),
                    flat_retirement(),
                    Fast,
                )
                .unwrap();
        let window = PageRange::new(page, PageOffset::new(1)).unwrap();
        let flat_funding = crate::metal::memory::allocator::fund_pend_pool::<FlatPermit>();
        let grant = |right| {
            let receiver = Box::leak(Box::new(HoldingSlot::new()));
            issuer
                .issue(
                    &ordinary,
                    RootSupply::new(flat_funding.supply, receiver),
                    window,
                    right,
                    Fast,
                )
                .unwrap()
                .0
        };
        let hold = grant(FlatRight::Hold);
        let placement = Box::leak(Box::new(HoldingRequest::new()))
            .prepare(
                HoldingOperation::HoldShared {
                    target: ordinary.id(),
                    at: page,
                    hold: hold.reference(),
                    publication: published.publication_id(),
                    cell: info.cell,
                },
                Fast,
            )
            .unwrap();
        assert_eq!(
            ordinary.hold_shared(page, &published, info.cell, hold, placement, Fast),
            Err(flat::Error::Cell(CellError::Access))
        );
        placement.cancel().unwrap();
        assert_eq!(ordinary.inspect(page), Ok(None));
        let select = grant(FlatRight::Select);
        let zero = Box::leak(Box::new(MaintenanceZero::new()));
        let (maintenance_grant, _) = published
            .issue_access(
                RootSupply::new(physical_funding.supply, physical_slot),
                bytes,
                zero.access_request(round),
                Fast,
            )
            .unwrap();
        assert!(
            flat.select_shared(
                held,
                select,
                maintenance_grant,
                bytes,
                byte_request,
                access,
                Fast,
            )
            .is_err()
        );
        maintenance_grant.release().unwrap();
        physical_funding
            .root(&published, maintenance_grant.pend_id())
            .reclaim(Fast)
            .unwrap();
        physical_funding.finish();
        assert_eq!(access.observe(), Ok(None));
        ordinary.begin_delete(ordinary_delete, Fast).unwrap();
        assert_eq!(
            ordinary.advance_retirement(ordinary_delete, Fast),
            Ok(flat::RetirementProgress::Retired)
        );
        ordinary_delete
            .acknowledge(ordinary_delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        for grant in [hold, select] {
            grant.release().unwrap();
            flat_funding
                .root(&ordinary_object, grant.pend_id())
                .reclaim(Fast)
                .unwrap();
        }
        flat_funding.finish();
        ordinary_object.revoke(Fast).unwrap();
        assert_eq!(
            ordinary_object.advance(Fast).unwrap(),
            ObjectProgress::Detached
        );
        let returned = ordinary_position.returned().unwrap().unwrap();
        let _ = returned.take().unwrap();
        returned.retire(Fast).unwrap();
        ordinary_home.begin_close().unwrap();
        assert!(
            (0..16).any(|_| ordinary_home.advance_close(Fast).unwrap() == CloseProgress::Retired)
        );
        assert_eq!(
            allowance.balance().unwrap().occupied().get(),
            initial_budget.occupied().get() + PAGE
        );

        let boundary = ContentBoundary {
            held,
            maintenance: round,
            after: None,
        };
        let (abandoned, evidence, confirmation) = confirm(
            &flat,
            &content,
            ContentSpec {
                boundary,
                action: ContentAction::Restore(NonZeroU64::new(1).unwrap()),
            },
        );
        content.release().unwrap();
        assert_eq!(
            flat.inspect_content(&content, abandoned.decision, Fast),
            Err(flat::Error::Pend(pend::Error::Exhausted))
        );
        let lookup = confirmation.observe(abandoned.issue).unwrap().unwrap();
        assert_eq!(lookup, abandoned);
        confirmation.acknowledge(abandoned).unwrap();
        let funding = Box::leak(Box::new(crate::metal::memory::allocator::fund_pend_pool()));
        let issuer = Box::leak(Box::new(ContentEvidenceIssue::new()))
            .claim(funding.supply)
            .unwrap();
        assert!(matches!(
            flat.offer_content_evidence(&history, abandoned.spec, &issuer, Fast),
            Err(flat::Error::Scope)
        ));
        let (foreign, foreign_delete, foreign_roles) = create_recoverable();
        let foreign_history = &foreign_roles[RECOVERY_ROLE_COUNT - 2];
        assert_eq!(
            flat.inspect_content(foreign_history, lookup.decision, Fast),
            Err(flat::Error::Pend(pend::Error::Receiver))
        );
        foreign.begin_delete(foreign_delete, Fast).unwrap();
        assert_eq!(
            foreign.advance_retirement(foreign_delete, Fast),
            Ok(flat::RetirementProgress::Retired)
        );
        foreign_delete
            .acknowledge(foreign_delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        let ContentHistoryDiscovery::Found {
            decision: prepared,
            next,
        } = flat
            .discover_content_history(&history, None, NonZeroUsize::MIN, Fast)
            .unwrap()
        else {
            panic!("independent history recipient must find the lost original result")
        };
        assert_eq!(prepared.id, lookup.decision);
        assert_eq!(
            flat.discover_content_history(foreign_history, Some(next), NonZeroUsize::MIN, Fast),
            Err(flat::Error::Pend(pend::Error::Receiver))
        );
        assert_eq!(prepared.state, ContentState::Prepared);
        flat.begin_delete(delete, Fast).unwrap();
        let cancelled = flat
            .inspect_content(&history, lookup.decision, Fast)
            .unwrap();
        assert_eq!(cancelled.state, ContentState::Cancelled);
        assert!(
            flat.open_content(
                boundary,
                ticket,
                &current,
                abandoned.decision,
                &evidence,
                Fast
            )
            .is_err()
        );
        assert!(flat.acknowledge_content(&history, prepared, Fast).is_err());
        if ACK_FIRST {
            flat.acknowledge_content(&history, cancelled, Fast).unwrap();
            assert_eq!(
                flat.inspect_content(&history, lookup.decision, Fast),
                Err(flat::Error::Content(flat::ContentError::Gone))
            );
            assert_eq!(flat.inspect(page), Ok(Some(info)));
        }
        current.release().unwrap();
        flat.withdraw_candidate(boundary, ticket, delete, Fast)
            .unwrap();
        assert_eq!(flat.inspect(page), Ok(None));
        let MaintenanceRequestState::Done(outcome) = ticket.observe().unwrap() else {
            panic!("original Candidate withdrawal receipt");
        };
        assert_eq!(outcome.held, held);
        assert_eq!(outcome.round, round);
        assert_eq!(outcome.result, MaintenanceResult::Released);
        assert!(!outcome.taken_over);
        assert_eq!(delete.receiver().observe(), Ok(None));
        assert_eq!(returning.observe(), Ok(Some(info.cell)));
        published.revoke(Fast).unwrap();
        assert!((0..16).any(|_| published.advance(Fast).unwrap() == ObjectProgress::Detached));
        let original = position.returned().unwrap().unwrap();
        let custody = original.take().unwrap();
        assert_eq!(custody.id(), info.cell);
        assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
        original.retire(Fast).unwrap();
        home.begin_close().unwrap();
        assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
        let mut retired = None;
        unsafe { returning.retire(info.cell, &mut retired, Fast) }.unwrap();
        let receipt = begin_return(retired.unwrap());
        let completed = receipt.finish(Fast).unwrap();
        assert_eq!(completed.allocation, allocation);
        assert_eq!(completed.physical, physical);
        receipt.acknowledge().unwrap();
        ticket.acknowledge(outcome).unwrap();
        if ACK_FIRST {
            evidence.release().unwrap();
            assert_eq!(allowance.balance(), Ok(initial_budget));
            assert_eq!(
                flat.advance_retirement(delete, Fast),
                Ok(flat::RetirementProgress::Retired)
            );
            delete
                .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
                .unwrap();
            return;
        }
        assert_eq!(
            flat.inspect_content(&history, lookup.decision, Fast),
            Ok(cancelled)
        );
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Err(flat::Error::Conflict)
        );
        if LOSE_HISTORY {
            history.release().unwrap();
            assert_eq!(
                flat.discover_content_history(&history, None, NonZeroUsize::MIN, Fast),
                Err(flat::Error::Pend(pend::Error::Exhausted))
            );
            assert_eq!(flat.phase(), Ok(flat::Phase::Shutting));
            assert_eq!(
                flat.advance_retirement(delete, Fast),
                Err(flat::Error::Conflict)
            );
            assert_eq!(delete.receipt(), Ok(None));
            evidence.release().unwrap();
            assert_eq!(allowance.balance(), Ok(initial_budget));
            return;
        }
        assert_eq!(
            flat.acknowledge_content(foreign_history, cancelled, Fast),
            Err(flat::Error::Pend(pend::Error::Receiver))
        );
        let ContentHistoryDiscovery::Found {
            decision: discovered,
            ..
        } = flat
            .discover_content_history(&history, None, NonZeroUsize::MIN, Fast)
            .unwrap()
        else {
            panic!("terminal history survives original caller and Holding")
        };
        assert_eq!(discovered, cancelled);
        flat.acknowledge_content(&history, discovered, Fast)
            .unwrap();
        assert!(
            flat.inspect_content(&history, lookup.decision, Fast)
                .is_err()
        );
        assert_eq!(confirmation.observe(abandoned.issue), Ok(None));
        evidence.release().unwrap();
        assert_eq!(allowance.balance(), Ok(initial_budget));
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(flat::RetirementProgress::Retired)
        );
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
    })
    .join()
    .unwrap();
}

fn confirm(
    flat: &Flat,
    authority: &RecoveryHolding,
    spec: ContentSpec,
) -> (
    ContentConfirmationReceipt,
    ContentEvidence,
    &'static ContentConfirmation,
) {
    let funding = Box::leak(Box::new(crate::metal::memory::allocator::fund_pend_pool()));
    let issue = Box::leak(Box::new(ContentEvidenceIssue::new()))
        .claim(funding.supply)
        .unwrap();
    let offer = flat
        .offer_content_evidence(authority, spec, &issue, Fast)
        .unwrap();
    let (target, permit) = offer.terms(0).unwrap();
    assert_eq!(permit.spec(), spec);
    let receiver = Box::leak(Box::new(ContentEvidenceReceiver::new()))
        .claim()
        .unwrap();
    let consent = receiver.consent(offer, 0, target, permit, Fast).unwrap();
    let request = Box::leak(Box::new(ContentConfirmation::new()));
    let receipt = flat
        .confirm_content(authority, spec, &issue, offer, consent, request, Fast)
        .unwrap();
    assert_eq!(request.observe(receipt.issue), Ok(Some(receipt)));
    assert_eq!(
        flat.confirm_content(authority, spec, &issue, offer, consent, request, Fast),
        Ok(receipt)
    );
    let (evidence, _) = receiver.read(receipt.evidence).unwrap().unwrap();
    (receipt, evidence, request)
}

#[test]
fn shared_candidate_withdrawal_uses_original_return_even_after_root_retires() {
    std::thread::spawn(shared_candidate_withdrawal::<false>)
        .join()
        .unwrap();
    std::thread::spawn(shared_candidate_withdrawal::<true>)
        .join()
        .unwrap();
}

fn shared_candidate_withdrawal<const DELETE: bool>() {
    local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
    let (_, allowance) = source(&mut None, 8 * PAGE);
    let before = allowance.balance().unwrap();
    let (flat, delete, [content, _, current, _, _, settlement, _, hold, _]) = create_recoverable();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
    let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let slot = Box::leak(Box::new(
        CellSlot::for_ordinary(Box::leak(Box::new(AccessStorage::<1>::new()))).unwrap(),
    ));
    let request = Box::leak(Box::new(MaintenanceRequest::new()));
    let (material, spending, close) = one_cell_page(&allowance);
    let allocation = material.id();
    let physical = material.physical();
    let page = PageOffset::new(0);
    let closed = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    closed.begin_close().unwrap();
    let (material, error) = flat
        .create_shared_candidate(
            page,
            closed.directory(),
            object,
            returning,
            slot,
            spending,
            material,
            &hold,
            &content,
            &current,
            settlement.reference(),
            request,
            Fast,
        )
        .err()
        .unwrap();
    assert_eq!(
        error,
        flat::Error::Cell(CellError::Cage(crate::basis::cage::Error::Shutting))
    );
    assert_eq!(material.id(), allocation);
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(flat.inspect(page), Ok(None));

    // The four distinct founding roles share their Origin and Edge Pool,
    // but still require four real Node pins. The nineteen-member Turn
    // must refuse when this executor supplies only eighteen nodes.
    let (material, error) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                local::supply::<{ RECOVERY_ROLE_COUNT + 8 }>();
                flat.create_shared_candidate(
                    page,
                    home.directory(),
                    object,
                    returning,
                    slot,
                    spending,
                    material,
                    &hold,
                    &content,
                    &current,
                    settlement.reference(),
                    request,
                    Fast,
                )
                .err()
                .expect("one missing local Turn node")
            })
            .join()
            .unwrap()
    });
    assert_eq!(
        error,
        flat::Error::Acquire(crate::metal::sync::treaty::TurnAcquireError::Capacity)
    );
    assert_eq!(material.id(), allocation);
    assert_eq!(material.physical(), physical);
    assert_eq!(returning.reservation(), Ok(None));
    assert!(object.returned().unwrap().is_none());
    assert_eq!(flat.inspect(page), Ok(None));
    let (published, (held, round, ticket)) = flat
        .create_shared_candidate(
            page,
            home.directory(),
            object,
            returning,
            slot,
            spending,
            material,
            &hold,
            &content,
            &current,
            settlement.reference(),
            request,
            Fast,
        )
        .ok()
        .unwrap();
    close.revoke().unwrap();
    spending.release().unwrap();
    let original = flat.inspect(page).unwrap().unwrap();
    assert_eq!(returning.reservation(), Ok(Some(original.cell)));
    assert_eq!(
        flat.maintenance_phase(held, round, Fast),
        Ok(MaintenancePhase::Quiescent { after: None })
    );
    published.revoke(Fast).unwrap();
    assert_eq!(published.advance(Fast).unwrap(), ObjectProgress::Detached);
    let detached = object.returned().unwrap().unwrap();
    let custody = detached.take().unwrap();
    detached.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    current.release().unwrap();
    flat.begin_delete(delete, Fast).unwrap();
    if DELETE {
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(flat::RetirementProgress::OriginalReturn(original.cell))
        );
    } else {
        flat.withdraw_candidate(
            ContentBoundary {
                held,
                maintenance: round,
                after: None,
            },
            ticket,
            delete,
            Fast,
        )
        .unwrap();
    }
    assert_eq!(flat.inspect(page), Ok(None));
    assert_eq!(delete.receiver().observe(), Ok(None));
    assert_eq!(returning.observe(), Ok(Some(original.cell)));
    assert_eq!(custody.id(), original.cell);
    let mut retired = None;
    unsafe {
        custody
            .placed_return()
            .unwrap()
            .retire(original.cell, &mut retired, Fast)
    }
    .unwrap();
    let refund = begin_return(retired.unwrap());
    let completed = refund.finish(Fast).unwrap();
    assert_eq!(completed.allocation, allocation);
    assert_eq!(completed.physical, physical);
    refund.acknowledge().unwrap();
    let MaintenanceRequestState::Done(receipt) = ticket.observe().unwrap() else {
        panic!("original Candidate withdrawal completion");
    };
    ticket.acknowledge(receipt).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(flat::RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn restore_consumes_exact_evidence_and_reports_the_original_publication() {
    std::thread::spawn(restore_and_preserve::<false>)
        .join()
        .unwrap();
}

#[test]
fn accepted_delete_preserves_the_original_resident_without_live_release() {
    std::thread::spawn(restore_and_preserve::<true>)
        .join()
        .unwrap();
}

fn restore_and_preserve<const DELETE: bool>() {
    local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
    let (_, allowance) = source(&mut None, 8 * PAGE);
    let baseline = allowance.balance().unwrap();
    let (
        flat,
        delete,
        [
            content,
            _,
            current,
            current_release,
            settlement,
            settlement_release,
            select,
            candidate_hold,
            _,
        ],
    ) = create_recoverable();
    let (material, spending, spending_close) = one_cell_page(&allowance);
    let allocation = material.id();
    let physical = material.physical();
    let cell_slot = Box::leak(Box::new(
        CellSlot::for_ordinary(Box::leak(Box::new(AccessStorage::<1>::new()))).unwrap(),
    ));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
    let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let request = Box::leak(Box::new(MaintenanceRequest::new()));
    let page = PageOffset::new(0);
    let (published, (held, round, ticket)) = flat
        .create_shared_candidate(
            page,
            home.directory(),
            object,
            returning,
            cell_slot,
            spending,
            material,
            &candidate_hold,
            &content,
            &current,
            settlement_release.reference(),
            request,
            Fast,
        )
        .unwrap_or_else(|(_, error)| panic!("publish exact zero-image candidate: {error:?}"));
    spending_close.revoke().unwrap();
    spending.release().unwrap();
    let info = flat.inspect(page).unwrap().unwrap();
    assert_eq!(info.physical, physical);
    assert_eq!(returning.reservation(), Ok(Some(info.cell)));
    let physical_funding = crate::metal::memory::allocator::fund_pend_pool::<CellPermit>();
    let grant = Box::leak(Box::new(HoldingSlot::new()));
    let consumer = Box::leak(Box::new(ByteRequest::new()));
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let access_request = AccessRequest::for_direct_bytes(consumer, Rights::READ);
    assert!(matches!(
        published.issue_access(
            RootSupply::new(physical_funding.supply, grant),
            bytes,
            access_request,
            Fast
        ),
        Err(CellError::Shut)
    ));
    let boundary = ContentBoundary {
        held,
        maintenance: round,
        after: None,
    };

    // The authoritative image for this scenario is exactly one all-zero
    // page. Candidate construction has cleared that full actual page.
    let version = NonZeroU64::new(1).unwrap();
    let spec = ContentSpec {
        boundary,
        action: ContentAction::Restore(version),
    };
    let (restored, accepted, recovery) = confirm(&flat, &content, spec);
    let pending = flat
        .inspect_content(&content, restored.decision, Fast)
        .unwrap();
    assert_eq!(pending.state, ContentState::Prepared);
    assert!(flat.acknowledge_content(&content, pending, Fast).is_err());
    assert_eq!(
        flat.inspect_content(&current, restored.decision, Fast),
        Err(flat::Error::Scope)
    );
    recovery.acknowledge(restored).unwrap();
    assert_eq!(recovery.observe(restored.issue), Ok(None));
    assert_eq!(
        flat.inspect_content(&content, restored.decision, Fast),
        Ok(pending)
    );

    flat.open_content(
        boundary,
        ticket,
        &current,
        restored.decision,
        &accepted,
        Fast,
    )
    .unwrap();
    let terminal = flat
        .inspect_content(&content, restored.decision, Fast)
        .unwrap();
    let ContentState::Restored(publication) = terminal.state else {
        panic!("original committed content publication");
    };
    assert_eq!(publication.version, version);
    assert!(flat.acknowledge_content(&content, pending, Fast).is_err());
    flat.acknowledge_content(&content, terminal, Fast).unwrap();
    let access = Box::leak(Box::new(AccessPreparation::new()));
    let (physical_holding, _) = published
        .issue_access(
            RootSupply::new(physical_funding.supply, grant),
            bytes,
            access_request,
            Fast,
        )
        .unwrap();
    let mut wrong_publication = publication;
    wrong_publication.version = NonZeroU64::new(2).unwrap();
    assert_eq!(
        flat.select_recoverable_shared(
            held,
            wrong_publication,
            &select,
            physical_holding,
            bytes,
            access_request,
            access,
            Fast,
        ),
        Err(flat::Error::Scope)
    );
    assert_eq!(access.observe(), Ok(None));
    let id = flat
        .select_recoverable_shared(
            held,
            publication,
            &select,
            physical_holding,
            bytes,
            access_request,
            access,
            Fast,
        )
        .unwrap();
    assert_eq!(access.observe(), Ok(Some(id)));
    access.cancel(id, Fast).unwrap();
    physical_holding.release().unwrap();
    physical_funding
        .root(&published, physical_holding.pend_id())
        .reclaim(Fast)
        .unwrap();
    physical_funding.finish();
    // Original metadata may retire while the actual Resident still owns
    // its content and independently funded disposition.
    published.revoke(Fast).unwrap();
    assert_eq!(published.advance(Fast).unwrap(), ObjectProgress::Detached);
    let original = object.returned().unwrap().unwrap();
    let custody = original.take().unwrap();
    assert_eq!(custody.id(), info.cell);
    assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
    let (custody, error) = custody.into_private(Fast).err().unwrap();
    assert_eq!(error, CellError::Access);
    original.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let MaintenanceRequestState::Done(opened) = ticket.observe().unwrap() else {
        panic!("exact initial maintenance completion");
    };
    assert_eq!(opened.result, MaintenanceResult::Opened);
    ticket.acknowledge(opened).unwrap();

    if !DELETE {
        resume_after_takeover(&flat, held, version, &content, &current, &settlement);
    }

    // The resident has the same trusted all-zero snapshot after only a
    // read access was prepared and cancelled. Confirm that saved image
    // under the exact new read-only maintenance round before returning.
    fulfill_preserve_and_refund::<DELETE>(
        &flat,
        delete,
        &content,
        [&current, &current_release, &settlement],
        &accepted,
        info,
        version,
        allocation,
        custody.placed_return().unwrap(),
    );
    accepted.release().unwrap();
    assert_eq!(allowance.balance(), Ok(baseline));
}

fn resume_after_takeover(
    flat: &Flat,
    held: flat::HeldAt,
    version: NonZeroU64,
    authority: &RecoveryHolding,
    current: &RecoveryHolding,
    successor: &RecoveryHolding,
) {
    let request = Box::leak(Box::new(MaintenanceRequest::new()));
    let ticket = flat
        .prepare_resident_maintenance(held, current, successor.reference(), request, Fast)
        .unwrap();
    flat.accept_resident_maintenance(held, ticket, successor, Fast)
        .unwrap();
    let maintenance = flat
        .begin_resident_maintenance(held, ticket, current, Fast)
        .unwrap();
    assert_eq!(
        ticket.observe(),
        Ok(MaintenanceRequestState::Active(maintenance))
    );
    assert_eq!(ticket.takeover_recorded(), Ok(false));
    flat.takeover_resident_maintenance(held, maintenance, ticket, successor, Fast)
        .unwrap();
    assert_eq!(
        ticket.observe(),
        Ok(MaintenanceRequestState::Active(maintenance))
    );
    assert_eq!(ticket.takeover_recorded(), Ok(true));
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Quiescent { after: None })
    );
    let boundary = ContentBoundary {
        held,
        maintenance,
        after: None,
    };
    let spec = ContentSpec {
        boundary,
        action: ContentAction::Resume(version),
    };
    let (confirmed, accepted, confirmation) = confirm(flat, authority, spec);
    let pending = flat
        .inspect_content(authority, confirmed.decision, Fast)
        .unwrap();
    assert_eq!(pending.state, ContentState::Prepared);
    let active = ticket.observe().unwrap();
    let admission = flat
        .observe_quiescence(held, maintenance, None, Fast)
        .unwrap();
    assert_eq!(
        flat.open_content(
            boundary,
            ticket,
            current,
            confirmed.decision,
            &accepted,
            Fast
        ),
        Err(flat::Error::Scope)
    );
    assert_eq!(ticket.observe(), Ok(active));
    assert!(flat.observe_quiescence(held, maintenance, None, Fast) == Ok(admission));
    assert_eq!(
        flat.inspect_content(authority, confirmed.decision, Fast),
        Ok(pending)
    );
    flat.open_content(
        boundary,
        ticket,
        successor,
        confirmed.decision,
        &accepted,
        Fast,
    )
    .unwrap();
    let resumed = flat
        .inspect_content(authority, confirmed.decision, Fast)
        .unwrap();
    assert!(
        matches!(resumed.state, ContentState::Resumed(publication) if publication.version == version && publication.decision == confirmed.decision)
    );
    let MaintenanceRequestState::Done(opened) = ticket.observe().unwrap() else {
        panic!("resumed round");
    };
    assert_eq!(opened.result, MaintenanceResult::Opened);
    assert!(opened.taken_over);
    // The publication persists without an outstanding Cell Care. Acknowledging
    // its content history does not reattach or close the original round.
    assert_eq!(
        flat.maintenance_phase(held, maintenance, Fast),
        Err(flat::Error::Cell(CellError::Scope))
    );
    assert_eq!(ticket.takeover_recorded(), Ok(true));
    ticket.acknowledge(opened).unwrap();
    assert_eq!(ticket.takeover_recorded(), Err(flat::Error::Scope));
    flat.acknowledge_content(authority, resumed, Fast).unwrap();
    confirmation.acknowledge(confirmed).unwrap();
    accepted.release().unwrap();
}

fn fulfill_preserve_and_refund<const DELETE: bool>(
    flat: &Flat,
    delete: FlatDelete,
    authority: &RecoveryHolding,
    [current, release, successor]: [&RecoveryHolding; 3],
    old_evidence: &ContentEvidence,
    original: flat::HoldingObservation,
    version: NonZeroU64,
    allocation: AllocationId,
    returning: &'static CellReturn,
) {
    let held = original.held;
    let request = Box::leak(Box::new(MaintenanceRequest::new()));
    let (ticket, maintenance) = if DELETE {
        flat.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Err(flat::Error::Conflict)
        );
        // Committing the original full-range DELETE retains a separate
        // preservation path after the ordinary actor's roles end.
        current.release().unwrap();
        release.release().unwrap();
        flat.begin_resident_maintenance_for_delete(held, delete, successor, request, Fast)
            .unwrap()
    } else {
        let ticket = flat
            .prepare_resident_maintenance(held, current, successor.reference(), request, Fast)
            .unwrap();
        flat.accept_resident_maintenance(held, ticket, successor, Fast)
            .unwrap();
        let maintenance = flat
            .begin_resident_maintenance(held, ticket, current, Fast)
            .unwrap();
        (ticket, maintenance)
    };
    if !DELETE {
        flat.takeover_resident_maintenance(held, maintenance, ticket, successor, Fast)
            .unwrap();
        assert_eq!(ticket.takeover_recorded(), Ok(true));
        assert_eq!(
            flat.takeover_resident_maintenance(held, maintenance, ticket, successor, Fast),
            Err(flat::Error::Scope)
        );
    }
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Quiescent { after: None })
    );
    let boundary = ContentBoundary {
        held,
        maintenance,
        after: None,
    };
    let spec = ContentSpec {
        boundary,
        action: ContentAction::Preserve(version),
    };
    let (confirmed, saved, recovery) = confirm(flat, authority, spec);
    if DELETE {
        // The still-live Restore evidence from the previous round cannot
        // discharge this separately confirmed Preserve decision.
        assert!(
            flat.release_content_for_delete(
                boundary,
                ticket,
                delete,
                confirmed.decision,
                old_evidence,
                Fast,
            )
            .is_err()
        );
        assert_eq!(flat.inspect(held.start), Ok(Some(original)));
        assert_eq!(
            ticket.observe(),
            Ok(MaintenanceRequestState::Active(maintenance))
        );
        successor.release().unwrap();
        let original = flat.retirement_maintenance(delete, Fast).unwrap().unwrap();
        assert_eq!(original.held, held);
        assert_eq!(original.round, maintenance);
        assert_eq!(original.request, ticket);
        flat.release_content_for_delete(
            boundary,
            original.request,
            delete,
            confirmed.decision,
            &saved,
            Fast,
        )
        .unwrap();
    } else {
        // The original grant is still live, but no longer controls this round.
        // Reject the stale controller without committing content or the exit.
        assert_eq!(
            flat.release_content(
                boundary,
                ticket,
                current,
                release,
                confirmed.decision,
                &saved,
                Fast,
            ),
            Err(flat::Error::Scope)
        );
        assert_eq!(flat.inspect(held.start), Ok(Some(original)));
        assert_eq!(
            ticket.observe(),
            Ok(MaintenanceRequestState::Active(maintenance))
        );
        assert_eq!(
            flat.inspect_content(authority, confirmed.decision, Fast)
                .unwrap()
                .state,
            ContentState::Prepared
        );
        flat.release_content(
            boundary,
            ticket,
            successor,
            release,
            confirmed.decision,
            &saved,
            Fast,
        )
        .unwrap();
    }
    assert_eq!(flat.inspect(held.start), Ok(None));
    let mut retired = None;
    assert_eq!(delete.receiver().observe(), Ok(None));
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(returning.observe(), Ok(Some(original.cell)));
    unsafe { returning.retire(original.cell, &mut retired, Fast) }.unwrap();
    let receipt = begin_return(retired.unwrap());
    let completed = receipt.finish(Fast).unwrap();
    assert_eq!(completed.allocation, allocation);
    assert_eq!(completed.physical, original.physical);
    receipt.acknowledge().unwrap();

    let decision = flat
        .inspect_content(authority, confirmed.decision, Fast)
        .unwrap();
    assert_eq!(decision.state, ContentState::Preserved(version));
    flat.acknowledge_content(authority, decision, Fast).unwrap();
    recovery.acknowledge(confirmed).unwrap();
    saved.release().unwrap();

    let MaintenanceRequestState::Done(outcome) = ticket.observe().unwrap() else {
        panic!("original release outcome");
    };
    assert_eq!(outcome.result, MaintenanceResult::Released);
    assert_eq!(outcome.held, held);
    assert_eq!(outcome.round, maintenance);
    assert_eq!(outcome.after, boundary.after);
    assert_eq!(outcome.taken_over, !DELETE);
    ticket.acknowledge(outcome).unwrap();
    if !DELETE {
        flat.begin_delete(delete, Fast).unwrap();
    }
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(flat::RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
}
