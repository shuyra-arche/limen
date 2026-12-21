use core::num::{NonZeroU64, NonZeroUsize};

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{ByteOffset, ByteRange, PageCount, PageSize},
};

use super::{Box, Fast, PAGE, begin_return, flat_retirement, flat_slot, one_cell_page, source};
use crate::{
    basis::{
        cage::{
            CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, consent::Revoker,
        },
        care::{CarePhase, CareRequest, CareRequestState, CareResult, CareZero},
        hold::{
            self, ContentConfirmation, ContentConfirmationReceipt, ContentEvidenceIssue,
            ContentEvidenceReceiver, ContentHistoryDiscovery, ContentStorage, Flat, FlatDelete,
            FlatPermit, FlatRight, RECOVERY_ROLE_COUNT, RecoveryHolding, RecoveryIssue,
            RecoveryReceiver, SlotOperation, SlotRequest,
            data::{Action, Boundary, DecisionState, Evidence, Spec},
        },
        material::{
            CellObject, CellPermit, CellReturn, CellStorage, Error as CellError, Rights,
            direct::ByteRequest, grip,
        },
        pend::{self, HoldingSlot, RootSupply},
    },
    utils::{allocator::treaty::AllocationId, sync::local},
};

fn create_recoverable(
    slot: &'static hold::FlatStorage,
) -> (
    Flat,
    FlatDelete,
    [RecoveryHolding; RECOVERY_ROLE_COUNT - 1],
    CageOwner,
) {
    let retirement =
        hold::FlatRetirement::with_recovery(Box::leak(Box::new(RecoveryReceiver::new()))).unwrap();
    let retirement = Box::leak(Box::new(retirement));
    let delete = retirement.delete_receiver().unwrap();
    let storage = Box::leak(Box::new(ContentStorage::<2>::new()));
    let (home, object) =
        crate::basis::hold::FlatStorage::recovery_home::<{ RECOVERY_ROLE_COUNT + 4 }>();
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
    let funding = Box::leak(Box::new(crate::utils::allocator::fund_pend_pool()));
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
    (flat, delete, grants, home)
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
fn acknowledge_before_candidate_withdrawal_and_reissue_the_same_flat_in_both_modes() {
    withdraw_candidate_with_history::<false, true>();
}

fn ordinary_round_trip(
    slot: &'static hold::FlatStorage,
    allowance: &super::Allowance,
    stale: Option<hold::HeldAt>,
) -> hold::HeldAt {
    let (flat, issuer, delete, funding) =
        super::FundedFlat::publish::<4>(slot, PageCount::new(1), PageSize::new(PAGE).unwrap());
    let page = PageOffset::new(0);
    let range = PageRange::new(page, PageOffset::new(1)).unwrap();
    let (hold, _) = funding.grant(&flat, &issuer, range, FlatRight::Hold);
    let (at, cell, allocation) =
        super::flat_instance_reuse::place_page(allowance, &flat, page, hold);
    if let Some(stale) = stale {
        assert_eq!(at.start, stale.start);
        assert_eq!(flat.prepare_slot(stale).err(), Some(hold::Error::Scope));
        assert_eq!(flat.inspect(page).unwrap().unwrap().held, at);
    }
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::LocalReturn(cell))
    );
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    let mut material = None;
    unsafe { delete.receiver().retire(cell, &mut material, Fast) }.unwrap();
    let refund = begin_return(material.unwrap());
    assert_eq!(refund.finish(Fast).unwrap().allocation, allocation);
    refund.acknowledge().unwrap();
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    funding.finish();
    at
}

fn withdraw_candidate_with_history<const LOSE_HISTORY: bool, const ACK_FIRST: bool>() {
    std::thread::spawn(|| {
        local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
        let (_, allowance) = source(&mut None, 8 * PAGE);
        let initial_budget = allowance.balance().unwrap();
        let storage = flat_slot::<2>();
        let ordinary_before = ACK_FIRST.then(|| ordinary_round_trip(storage, &allowance, None));
        assert_eq!(allowance.balance(), Ok(initial_budget));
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
            _,
        ) = create_recoverable(storage);
        if let Some(old) = ordinary_before {
            assert_eq!(flat.prepare_slot(old).err(), Some(hold::Error::Scope));
        }
        let (material, spending, close_spending) = one_cell_page(&allowance);
        let allocation = material.id();
        let physical = material.physical();
        let slot = Box::leak(Box::new(
            CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
        ));
        let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let position: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
        let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
        let request = Box::leak(Box::new(CareRequest::new()));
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
            hold::Error::Scope | hold::Error::Pend(pend::Error::Receiver)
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
        let access = Box::leak(Box::new(grip::Palm::new()));
        let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
        assert_eq!(info.held, held);
        assert_eq!(info.physical, physical);
        assert_eq!(returning.reservation(), Ok(Some(info.cell)));
        assert_eq!(ticket.observe(), Ok(CareRequestState::Active(round)));
        assert_eq!(
            round.phase(&flat, held, Fast),
            Ok(CarePhase::Quiescent { after: None })
        );
        let direct = Box::leak(Box::new(ByteRequest::new()));
        let physical_funding = crate::utils::allocator::fund_pend_pool::<CellPermit>();
        let physical_slot = Box::leak(Box::new(HoldingSlot::new()));
        let byte_request = grip::Spec::for_direct_bytes(direct, Rights::READ);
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
        let flat_funding = crate::utils::allocator::fund_pend_pool::<FlatPermit>();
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
        let placement = Box::leak(Box::new(SlotRequest::new()))
            .prepare(
                SlotOperation::hold_shared(
                    ordinary.id(),
                    page,
                    hold.reference(),
                    published.publication_id(),
                    info.cell,
                ),
                Fast,
            )
            .unwrap();
        assert_eq!(
            ordinary.hold_shared(page, &published, info.cell, hold, placement, Fast),
            Err(hold::Error::Cell(CellError::Access))
        );
        placement.cancel().unwrap();
        assert_eq!(ordinary.inspect(page), Ok(None));
        let select = grant(FlatRight::Select);
        let zero = Box::leak(Box::new(CareZero::new()));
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
            Ok(hold::RetirementProgress::Retired)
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

        let boundary = Boundary {
            held,
            maintenance: round,
            after: None,
        };
        let (abandoned, evidence, confirmation) = confirm(
            &flat,
            &content,
            Spec {
                boundary,
                action: Action::Restore(NonZeroU64::new(1).unwrap()),
            },
        );
        content.release().unwrap();
        assert_eq!(
            flat.inspect_content(&content, abandoned.decision, Fast),
            Err(hold::Error::Pend(pend::Error::Exhausted))
        );
        let lookup = confirmation.observe(abandoned.issue).unwrap().unwrap();
        assert_eq!(lookup, abandoned);
        confirmation.acknowledge(abandoned).unwrap();
        assert_eq!(confirmation.acknowledge(abandoned), Err(hold::Error::Gone));
        let funding = Box::leak(Box::new(crate::utils::allocator::fund_pend_pool()));
        let issuer = Box::leak(Box::new(ContentEvidenceIssue::new()))
            .claim(funding.supply)
            .unwrap();
        assert!(matches!(
            flat.offer_content_evidence(&history, abandoned.spec, &issuer, Fast),
            Err(hold::Error::Scope)
        ));
        let (foreign, foreign_delete, foreign_roles, _) = create_recoverable(flat_slot::<2>());
        let foreign_history = &foreign_roles[RECOVERY_ROLE_COUNT - 2];
        assert_eq!(
            flat.inspect_content(foreign_history, lookup.decision, Fast),
            Err(hold::Error::Pend(pend::Error::Receiver))
        );
        foreign.begin_delete(foreign_delete, Fast).unwrap();
        assert_eq!(
            foreign.advance_retirement(foreign_delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        foreign_delete
            .acknowledge(foreign_delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        let mut cursor = None;
        let ContentHistoryDiscovery::Found(prepared) = flat
            .discover_content_history(&history, &mut cursor, NonZeroUsize::MIN, Fast)
            .unwrap()
        else {
            panic!("independent history recipient must find the lost original result")
        };
        assert_eq!(prepared.id, lookup.decision);
        let saved = cursor.expect("found the original decision");
        assert_eq!(
            flat.discover_content_history(foreign_history, &mut cursor, NonZeroUsize::MIN, Fast),
            Err(hold::Error::Pend(pend::Error::Receiver))
        );
        assert_eq!(cursor, Some(saved));
        assert_eq!(prepared.state, DecisionState::Prepared);
        flat.begin_delete(delete, Fast).unwrap();
        // The original DELETE holding has been released and acknowledged.
        // Repeating the accepted close must not try to consume it again.
        flat.begin_delete(delete, Fast).unwrap();
        let cancelled = flat
            .inspect_content(&history, lookup.decision, Fast)
            .unwrap();
        assert_eq!(cancelled.state, DecisionState::Cancelled);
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
        // Closure prevents reopening. Observing that answer and even trying
        // to spend the old proof leave the Candidate and its return intact.
        assert_eq!(
            flat.inspect_content(&history, lookup.decision, Fast),
            Ok(cancelled)
        );
        assert_eq!(ticket.observe(), Ok(CareRequestState::Active(round)));
        assert_eq!(returning.observe(), Ok(None));
        assert_eq!(returning.reservation(), Ok(Some(info.cell)));
        if ACK_FIRST {
            flat.acknowledge_content(&history, cancelled, Fast).unwrap();
            assert_eq!(
                flat.inspect_content(&history, lookup.decision, Fast),
                Err(hold::Error::Content(hold::ContentError::Gone))
            );
            assert_eq!(flat.inspect(page), Ok(Some(info)));
        }
        current.release().unwrap();
        flat.withdraw_candidate(boundary, ticket, delete, Fast)
            .unwrap();
        assert_eq!(flat.inspect(page), Ok(None));
        let CareRequestState::Done(outcome) = ticket.observe().unwrap() else {
            panic!("original Candidate withdrawal receipt");
        };
        assert_eq!(outcome.held, held);
        assert_eq!(outcome.round, round);
        assert_eq!(outcome.result, CareResult::Released);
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
                Ok(hold::RetirementProgress::Retired)
            );
            let original = delete.receipt().unwrap().unwrap();
            let ordinary_after = ordinary_round_trip(storage, &allowance, Some(held));
            assert_ne!(ordinary_before.unwrap().flat(), ordinary_after.flat());
            assert_eq!(flat.phase(), Err(hold::Error::Gone));
            assert_eq!(delete.receipt(), Ok(Some(original)));
            delete.acknowledge(original, Fast).unwrap();
            assert_eq!(allowance.balance(), Ok(initial_budget));
            return;
        }
        assert_eq!(
            flat.inspect_content(&history, lookup.decision, Fast),
            Ok(cancelled)
        );
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Err(hold::Error::Conflict)
        );
        if LOSE_HISTORY {
            history.release().unwrap();
            assert_eq!(
                flat.discover_content_history(&history, &mut cursor, NonZeroUsize::MIN, Fast),
                Err(hold::Error::Pend(pend::Error::Exhausted))
            );
            assert_eq!(cursor, Some(saved));
            assert_eq!(flat.phase(), Ok(hold::Phase::Retiring));
            assert_eq!(
                flat.advance_retirement(delete, Fast),
                Err(hold::Error::Conflict)
            );
            assert_eq!(delete.receipt(), Ok(None));
            evidence.release().unwrap();
            assert_eq!(allowance.balance(), Ok(initial_budget));
            return;
        }
        assert_eq!(
            flat.acknowledge_content(foreign_history, cancelled, Fast),
            Err(hold::Error::Pend(pend::Error::Receiver))
        );
        cursor = None;
        let ContentHistoryDiscovery::Found(discovered) = flat
            .discover_content_history(&history, &mut cursor, NonZeroUsize::MIN, Fast)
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
            Ok(hold::RetirementProgress::Retired)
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
    spec: Spec,
) -> (
    ContentConfirmationReceipt,
    Evidence,
    &'static ContentConfirmation,
) {
    let (receipt, evidence, request, _) = try_confirm(flat, authority, spec).unwrap();
    (receipt, evidence, request)
}

fn try_confirm(
    flat: &Flat,
    authority: &RecoveryHolding,
    spec: Spec,
) -> Result<
    (
        ContentConfirmationReceipt,
        Evidence,
        &'static ContentConfirmation,
        Revoker<hold::FlatId, Spec>,
    ),
    hold::Error,
> {
    let funding = Box::leak(Box::new(crate::utils::allocator::fund_pend_pool()));
    let issue = Box::leak(Box::new(ContentEvidenceIssue::new()))
        .claim(funding.supply)
        .unwrap();
    let offer = flat
        .offer_content_evidence(authority, spec, &issue, Fast)
        .unwrap();
    let (target, permit) = offer.terms(0).unwrap();
    assert_eq!(permit, spec);
    let receiver = Box::leak(Box::new(ContentEvidenceReceiver::new()))
        .claim()
        .unwrap();
    let changed = Spec {
        action: match spec.action {
            Action::Restore(v) => Action::Resume(v),
            Action::Resume(v) | Action::Preserve(v) => Action::Restore(v),
            Action::Discard => Action::Restore(NonZeroU64::MIN),
        },
        ..spec
    };
    assert!(matches!(
        receiver.consent(offer, 0, target, changed, Fast),
        Err(pend::Error::Receiver)
    ));
    let consent = receiver.consent(offer, 0, target, permit, Fast).unwrap();
    let request = Box::leak(Box::new(ContentConfirmation::new()));
    let receipt = flat.confirm_content(authority, spec, &issue, offer, consent, request, Fast)?;
    assert_eq!(request.observe(receipt.issue), Ok(Some(receipt)));
    assert_eq!(
        flat.confirm_content(authority, changed, &issue, offer, consent, request, Fast),
        Err(hold::Error::Conflict)
    );
    assert_eq!(
        request.acknowledge(ContentConfirmationReceipt {
            spec: changed,
            ..receipt
        }),
        Err(hold::Error::Gone)
    );
    assert_eq!(request.observe(receipt.issue), Ok(Some(receipt)));
    // An acknowledged issuer may reuse its position. Replay still requires
    // that original issuer, without depending on its current generation.
    issue.acknowledge(offer, [receipt.evidence]).unwrap();
    let later = flat
        .offer_content_evidence(authority, spec, &issue, Fast)
        .unwrap();
    assert_ne!(later.id(), offer.id());
    assert_eq!(request.observe(later.id()), Ok(None));
    assert_eq!(
        request.acknowledge(ContentConfirmationReceipt {
            issue: later.id(),
            ..receipt
        }),
        Err(hold::Error::Gone)
    );
    assert_eq!(request.observe(receipt.issue), Ok(Some(receipt)));
    let other = Box::leak(Box::new(ContentEvidenceIssue::new()))
        .claim(funding.supply)
        .unwrap();
    assert_eq!(
        flat.confirm_content(authority, spec, &other, offer, consent, request, Fast),
        Err(hold::Error::Pend(pend::Error::Receiver))
    );
    issue.withdraw(later).unwrap();
    assert_eq!(
        flat.confirm_content(authority, spec, &issue, offer, consent, request, Fast),
        Ok(receipt)
    );
    let (evidence, revoker) = receiver.read(receipt.evidence).unwrap().unwrap();
    Ok((receipt, evidence, request, revoker))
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
    let (flat, delete, [content, _, current, _, _, settlement, _, hold, _], _) =
        create_recoverable(flat_slot::<2>());
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
    let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let slot = Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
    ));
    let request = Box::leak(Box::new(CareRequest::new()));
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
        hold::Error::Cell(CellError::Cage(crate::basis::cage::Error::Shutting))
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
        hold::Error::Acquire(crate::utils::sync::treaty::TurnAcquireError::Capacity)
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
        round.phase(&flat, held, Fast),
        Ok(CarePhase::Quiescent { after: None })
    );
    published.revoke(Fast).unwrap();
    assert_eq!(published.advance(Fast).unwrap(), ObjectProgress::Detached);
    let detached = object.returned().unwrap().unwrap();
    let custody = detached.take().unwrap();
    detached.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    current.release().unwrap();
    if DELETE {
        flat.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(hold::RetirementProgress::OriginalReturn(original.cell))
        );
    } else {
        // The appointed receiver may still withdraw a closed Candidate
        // before DELETE. It cannot advance retirement until acceptance.
        assert_eq!(flat.phase(), Ok(hold::Phase::Living));
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Err(hold::Error::Scope)
        );
        flat.withdraw_candidate(
            Boundary {
                held,
                maintenance: round,
                after: None,
            },
            ticket,
            delete,
            Fast,
        )
        .unwrap();
        assert_eq!(flat.phase(), Ok(hold::Phase::Living));
        flat.begin_delete(delete, Fast).unwrap();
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
    let CareRequestState::Done(receipt) = ticket.observe().unwrap() else {
        panic!("original Candidate withdrawal completion");
    };
    ticket.acknowledge(receipt).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn restore_consumes_exact_evidence_and_reports_the_original_publication() {
    std::thread::spawn(|| restore_and_preserve(Preserve::Controlled))
        .join()
        .unwrap();
}

#[test]
fn accepted_delete_preserves_the_original_resident_without_live_release() {
    std::thread::spawn(|| restore_and_preserve(Preserve::Delete))
        .join()
        .unwrap();
}

#[test]
fn closing_distribution_blocks_fresh_evidence_but_keeps_the_resident() {
    std::thread::spawn(|| restore_and_preserve(Preserve::CloseBeforeIssue))
        .join()
        .unwrap();
}

#[test]
fn revoking_preserve_evidence_does_not_consume_the_delete_head() {
    std::thread::spawn(|| restore_and_preserve(Preserve::RevokeEvidence))
        .join()
        .unwrap();
}

#[test]
fn concurrent_delete_and_controlled_release_return_one_resident() {
    std::thread::spawn(|| restore_and_preserve(Preserve::Race))
        .join()
        .unwrap();
}

#[derive(Clone, Copy, PartialEq)]
enum Preserve {
    Race,
    Controlled,
    Delete,
    CloseBeforeIssue,
    RevokeEvidence,
}

fn restore_and_preserve(path: Preserve) {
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
        flat_home,
    ) = create_recoverable(flat_slot::<2>());
    let (material, spending, spending_close) = one_cell_page(&allowance);
    let allocation = material.id();
    let physical = material.physical();
    let cell_slot = Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
    ));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
    let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let request = Box::leak(Box::new(CareRequest::new()));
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
    let physical_funding = crate::utils::allocator::fund_pend_pool::<CellPermit>();
    let grant = Box::leak(Box::new(HoldingSlot::new()));
    let consumer = Box::leak(Box::new(ByteRequest::new()));
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let access_request = grip::Spec::for_direct_bytes(consumer, Rights::READ);
    assert!(matches!(
        published.issue_access(
            RootSupply::new(physical_funding.supply, grant),
            bytes,
            access_request,
            Fast
        ),
        Err(CellError::Shut)
    ));
    let boundary = Boundary {
        held,
        maintenance: round,
        after: None,
    };

    // The authoritative image for this scenario is exactly one all-zero
    // page. Candidate construction has cleared that full actual page.
    let version = NonZeroU64::new(1).unwrap();
    let spec = Spec {
        boundary,
        action: Action::Restore(version),
    };
    let (restored, accepted, recovery) = confirm(&flat, &content, spec);
    let pending = flat
        .inspect_content(&content, restored.decision, Fast)
        .unwrap();
    assert_eq!(pending.state, DecisionState::Prepared);
    assert!(flat.acknowledge_content(&content, pending, Fast).is_err());
    assert_eq!(
        flat.inspect_content(&current, restored.decision, Fast),
        Err(hold::Error::Scope)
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
    let DecisionState::Restored(publication) = terminal.state else {
        panic!("original committed content publication");
    };
    assert_eq!(publication.version, version);
    assert!(flat.acknowledge_content(&content, pending, Fast).is_err());
    flat.acknowledge_content(&content, terminal, Fast).unwrap();
    // The original publication outlives history. A spent proof cannot
    // open this round twice or change the original maintenance outcome.
    let opened = ticket.observe().unwrap();
    assert!(
        flat.open_content(
            boundary,
            ticket,
            &current,
            restored.decision,
            &accepted,
            Fast
        )
        .is_err()
    );
    assert_eq!(ticket.observe(), Ok(opened));
    let access = Box::leak(Box::new(grip::Palm::new()));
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
        Err(hold::Error::Scope)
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
    let CareRequestState::Done(opened) = ticket.observe().unwrap() else {
        panic!("exact initial maintenance completion");
    };
    assert_eq!(opened.result, CareResult::Opened);
    ticket.acknowledge(opened).unwrap();

    if path == Preserve::Controlled {
        resume_after_takeover(&flat, held, version, &content, &current, &settlement);
    }

    // The resident has the same trusted all-zero snapshot after only a
    // read access was prepared and cancelled. Confirm that saved image
    // under the exact new read-only maintenance round before returning.
    fulfill_preserve_and_refund(
        path,
        &flat_home,
        &flat,
        delete,
        &content,
        [&current, &current_release, &settlement, &settlement_release],
        &accepted,
        info,
        version,
        allocation,
        custody.placed_return().unwrap(),
    );
    accepted.release().unwrap();
    if matches!(path, Preserve::CloseBeforeIssue | Preserve::RevokeEvidence) {
        assert_ne!(allowance.balance(), Ok(baseline));
        assert_eq!(flat.inspect(held.start), Ok(Some(info)));
        assert_eq!(returning.reservation(), Ok(Some(info.cell)));
        assert_eq!(returning.observe(), Ok(None));
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Err(hold::Error::Conflict)
        );
        assert_eq!(delete.receipt(), Ok(None));
    } else {
        assert_eq!(allowance.balance(), Ok(baseline));
    }
}

fn resume_after_takeover(
    flat: &Flat,
    held: hold::HeldAt,
    version: NonZeroU64,
    authority: &RecoveryHolding,
    current: &RecoveryHolding,
    successor: &RecoveryHolding,
) {
    let request = Box::leak(Box::new(CareRequest::new()));
    let ticket = request
        .prepare_resident(flat, held, current, successor.reference(), Fast)
        .unwrap();
    assert_eq!(ticket.observe(), Ok(CareRequestState::Offered));
    assert_eq!(
        ticket.begin_resident(flat, held, current, Fast),
        Err(hold::Error::Conflict)
    );
    ticket.accept_resident(flat, held, successor, Fast).unwrap();
    // Retries of the same offer and consent cannot reopen the proposal
    // or spend the separately held right to take over the active round.
    assert_eq!(
        request.prepare_resident(flat, held, current, successor.reference(), Fast),
        Ok(ticket)
    );
    ticket.accept_resident(flat, held, successor, Fast).unwrap();
    assert_eq!(ticket.observe(), Ok(CareRequestState::Consented));
    let maintenance = ticket.begin_resident(flat, held, current, Fast).unwrap();
    assert_eq!(ticket.observe(), Ok(CareRequestState::Active(maintenance)));
    assert_eq!(ticket.takeover_recorded(), Ok(false));
    assert_eq!(
        ticket.accept_resident(flat, held, successor, Fast),
        Err(hold::Error::Conflict)
    );
    assert_eq!(ticket.takeover_recorded(), Ok(false));
    ticket
        .takeover_resident(flat, held, maintenance, successor, Fast)
        .unwrap();
    assert_eq!(ticket.observe(), Ok(CareRequestState::Active(maintenance)));
    assert_eq!(ticket.takeover_recorded(), Ok(true));
    assert_eq!(
        ticket.takeover_resident(flat, held, maintenance, successor, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(
        unsafe { maintenance.advance(flat, held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { maintenance.advance(flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    let boundary = Boundary {
        held,
        maintenance,
        after: None,
    };
    let spec = Spec {
        boundary,
        action: Action::Resume(version),
    };
    let (confirmed, accepted, confirmation) = confirm(flat, authority, spec);
    let pending = flat
        .inspect_content(authority, confirmed.decision, Fast)
        .unwrap();
    assert_eq!(pending.state, DecisionState::Prepared);
    let active = ticket.observe().unwrap();
    let admission = maintenance
        .observe_quiescence(flat, held, None, Fast)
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
        Err(hold::Error::Scope)
    );
    assert_eq!(ticket.observe(), Ok(active));
    assert!(maintenance.observe_quiescence(flat, held, None, Fast) == Ok(admission));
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
        matches!(resumed.state, DecisionState::Resumed(publication) if publication.version == version && publication.decision == confirmed.decision)
    );
    let CareRequestState::Done(opened) = ticket.observe().unwrap() else {
        panic!("resumed round");
    };
    assert_eq!(opened.result, CareResult::Opened);
    assert!(opened.taken_over);
    // The publication persists without an outstanding Cell Care. Acknowledging
    // its content history does not reattach or close the original round.
    assert_eq!(
        maintenance.phase(flat, held, Fast),
        Err(hold::Error::Cell(CellError::Scope))
    );
    assert_eq!(ticket.takeover_recorded(), Ok(true));
    ticket.acknowledge(opened).unwrap();
    assert_eq!(ticket.takeover_recorded(), Err(hold::Error::Scope));
    flat.acknowledge_content(authority, resumed, Fast).unwrap();
    confirmation.acknowledge(confirmed).unwrap();
    accepted.release().unwrap();
}

fn fulfill_preserve_and_refund(
    path: Preserve,
    home: &CageOwner,
    flat: &Flat,
    delete: FlatDelete,
    authority: &RecoveryHolding,
    [current, release, successor, settlement_release]: [&RecoveryHolding; 4],
    old_evidence: &Evidence,
    original: hold::SlotObservation,
    version: NonZeroU64,
    allocation: AllocationId,
    returning: &'static CellReturn,
) {
    let held = original.held;
    let request = Box::leak(Box::new(CareRequest::new()));
    let (ticket, maintenance) = if path != Preserve::Controlled {
        flat.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Err(hold::Error::Conflict)
        );
        // Committing the original full-range DELETE retains a separate
        // preservation path after the ordinary actor's roles end.
        current.release().unwrap();
        release.release().unwrap();
        request
            .begin_for_delete(flat, held, delete, successor, Fast)
            .unwrap()
    } else {
        let ticket = request
            .prepare_resident(flat, held, current, successor.reference(), Fast)
            .unwrap();
        ticket.accept_resident(flat, held, successor, Fast).unwrap();
        let maintenance = ticket.begin_resident(flat, held, current, Fast).unwrap();
        (ticket, maintenance)
    };
    if path == Preserve::Controlled {
        ticket
            .takeover_resident(flat, held, maintenance, successor, Fast)
            .unwrap();
        assert_eq!(ticket.takeover_recorded(), Ok(true));
        assert_eq!(
            ticket.takeover_resident(flat, held, maintenance, successor, Fast),
            Err(hold::Error::Scope)
        );
    }
    assert_eq!(
        unsafe { maintenance.advance(flat, held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { maintenance.advance(flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    let boundary = Boundary {
        held,
        maintenance,
        after: None,
    };
    let spec = Spec {
        boundary,
        action: Action::Preserve(version),
    };
    if path == Preserve::CloseBeforeIssue {
        home.begin_close().unwrap();
        assert!(matches!(
            try_confirm(flat, authority, spec),
            Err(hold::Error::Pend(pend::Error::DistributionClosed))
        ));
        assert_eq!(ticket.observe(), Ok(CareRequestState::Active(maintenance)));
        assert_eq!(
            delete.maintenance(flat, Fast).unwrap().unwrap().request,
            ticket
        );
        return;
    }
    let (confirmed, saved, recovery, revoker) = try_confirm(flat, authority, spec).unwrap();
    if path == Preserve::RevokeEvidence {
        revoker.revoke().unwrap();
        // A saved receipt is still observable. A second independent issue
        // cannot replace the pending decision or renew its revoked evidence.
        assert_eq!(recovery.observe(confirmed.issue), Ok(Some(confirmed)));
        assert!(matches!(
            try_confirm(flat, authority, spec),
            Err(hold::Error::Content(hold::ContentError::Busy))
        ));
        assert_eq!(
            flat.release_content_for_delete(
                boundary,
                ticket,
                delete,
                confirmed.decision,
                &saved,
                Fast
            ),
            Err(hold::Error::Content(hold::ContentError::Pend(
                pend::Error::Revoked
            )))
        );
        assert_eq!(
            flat.inspect_content(authority, confirmed.decision, Fast)
                .unwrap()
                .state,
            DecisionState::Prepared
        );
        assert_eq!(ticket.observe(), Ok(CareRequestState::Active(maintenance)));
        assert_eq!(
            delete.maintenance(flat, Fast).unwrap().unwrap().request,
            ticket
        );
        return;
    }
    if path == Preserve::Race {
        use crate::utils::sync::treaty::TurnMode::Slow;
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let controlled = scope.spawn(|| {
                local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
                start.wait();
                flat.release_content(
                    boundary,
                    ticket,
                    successor,
                    settlement_release,
                    confirmed.decision,
                    &saved,
                    Slow,
                )
            });
            start.wait();
            let closing = flat.release_content_for_delete(
                boundary,
                ticket,
                delete,
                confirmed.decision,
                &saved,
                Slow,
            );
            let controlled = controlled.join().unwrap();
            assert_ne!(
                controlled.is_ok(),
                closing.is_ok(),
                "{controlled:?} / {closing:?}"
            );
        });
    } else if path != Preserve::Controlled {
        // Closing distribution after confirmation preserves the original proof.
        home.begin_close().unwrap();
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
        assert_eq!(ticket.observe(), Ok(CareRequestState::Active(maintenance)));
        successor.release().unwrap();
        let original = delete.maintenance(flat, Fast).unwrap().unwrap();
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
            Err(hold::Error::Scope)
        );
        assert_eq!(flat.inspect(held.start), Ok(Some(original)));
        assert_eq!(ticket.observe(), Ok(CareRequestState::Active(maintenance)));
        assert_eq!(
            flat.inspect_content(authority, confirmed.decision, Fast)
                .unwrap()
                .state,
            DecisionState::Prepared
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
    // A late contender cannot return this page twice or change either receipt.
    assert!(
        flat.release_content_for_delete(boundary, ticket, delete, confirmed.decision, &saved, Fast)
            .is_err()
    );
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
    assert_eq!(decision.state, DecisionState::Preserved(version));
    flat.acknowledge_content(authority, decision, Fast).unwrap();
    recovery.acknowledge(confirmed).unwrap();
    saved.release().unwrap();

    let CareRequestState::Done(outcome) = ticket.observe().unwrap() else {
        panic!("original release outcome");
    };
    assert_eq!(outcome.result, CareResult::Released);
    assert_eq!(outcome.held, held);
    assert_eq!(outcome.round, maintenance);
    assert_eq!(outcome.after, boundary.after);
    assert_eq!(outcome.taken_over, path == Preserve::Controlled);
    ticket.acknowledge(outcome).unwrap();
    if path == Preserve::Controlled {
        flat.begin_delete(delete, Fast).unwrap();
    }
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
}

impl hold::RecoveryWindow {
    /// A real source and its Select owner for host-side withdrawal tests.
    pub(crate) fn sample_with_select() -> (Self, RecoveryHolding) {
        let (flat, _, roles, _) = create_recoverable(flat_slot::<2>());
        let pages = PageOffset::new(0)
            .range(limen_treaty::model::PageCount::new(1))
            .unwrap();
        (
            flat.recovery_window(pages, roles[1], roles[6], Fast)
                .unwrap(),
            roles[6],
        )
    }
}
