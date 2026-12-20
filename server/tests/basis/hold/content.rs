use crate::{
    basis::cage::consent::{self, IssueId},
    utils::sync::treaty::TurnAccess,
};
use core::{mem::MaybeUninit, num::NonZeroUsize};
use std::boxed::Box;

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{Alignment, ByteLength, ByteOffset, ByteRange, PageCount, PageSize},
};

use {
    crate::{
        basis::{
            cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
            care::{CareMode, CarePhase, CareRequest, CareSlice, CareZero},
            hold::{
                FlatPermit, FlatRetirement, FlatRight, FlatStorage, RetirementProgress,
                SlotOperation, SlotRequest, SlotStorage,
            },
            material::{CellObject, CellPermit, CellReturn, CellStorage, grip},
            pend::{
                HoldingSlot, RootSupply,
                initial::{Initial as InitialPend, InitialSpend},
            },
        },
        entry::boot::{
            Boot, Regions,
            tests::{describe, image, organization::retired, range},
        },
        utils::{
            allocator::treaty::{
                AllocationConstruction, Config, Initial, LookupObservation, MappedStorage,
                RamPurpose, RegionOrigin, Request, Search,
            },
            sync::treaty::{TurnMode::Fast, TurnWorkspace},
        },
    },
    metal::{
        boot::handoff::Descriptions, firmware::treaty::map::FirmwareMap,
        memory::access::treaty::ram::MappedRange,
    },
};

use super::index::ContentIndex;
use super::*;
use crate::basis::hold::TurnScope;

// Use actual generated Holding, maintenance and access identities from the
// existing Ordinary path. The independently exercised subject is the content
// decision state machine, not an authorized Recoverable Flat publication.
pub(in crate::basis::hold) fn boundaries()
-> (Boundary, Boundary, crate::basis::hold::ConversionSource) {
    const PAGE: u64 = 4096;
    const BASE: u64 = 0x100_000;
    const ORIGIN: RegionOrigin = RegionOrigin::Uefi { attributes: 8 };

    #[repr(align(8))]
    struct Descriptors([u8; 40]);
    #[repr(align(4096))]
    struct Backing<const N: usize>([MaybeUninit<u8>; N]);

    let pages = |start, end| range(BASE + start * PAGE, BASE + end * PAGE);
    let mut descriptors = Descriptors([0; 40]);
    describe(&mut descriptors.0, 7, BASE, 13, 8);
    let map = FirmwareMap::new(&descriptors.0, 40, 1, 1).unwrap();
    let descriptions = Descriptions::new();
    let boot = Boot::new(0, image(), Some(map), &descriptions);
    let exclusions = boot.exclusions_for(image(), image());
    let evidence = retired(pages(0, 13));
    let mut scratch = [None; 3];
    let mut regions = Regions::organize(
        &boot,
        &exclusions,
        ByteLength::new(PAGE),
        Some(&evidence),
        &mut scratch,
    )
    .unwrap();
    let backing = Box::leak(Box::new(Backing([MaybeUninit::uninit(); 8192])));
    let mut mapping = Some(unsafe { MappedRange::new(pages(4, 6), &mut backing.0) }.unwrap());
    let config = Config {
        granule: ByteLength::new(PAGE),
        maximum: ByteLength::new(16 * PAGE),
        regions: 3,
        grains: 16,
        roots: 8,
        allocations: 4,
        returns: 6,
        allowances: 2,
        edits: 128,
    };
    let mut allowance = None;
    let mut original = None;
    unsafe {
        regions.allocator(
            &mut mapping,
            config,
            8 * PAGE,
            &mut allowance,
            &mut [Initial::new(pages(0, 3), &mut original)],
        )
    }
    .unwrap();
    let allowance = allowance.unwrap();
    let initial = Box::leak(Box::new(InitialSpend::for_cells()));
    let mut spending = None;
    let mut closing = None;
    let alignment = Alignment::new(PAGE).unwrap();
    unsafe {
        initial.publish_initial(
            &allowance,
            ByteLength::new(PAGE),
            alignment,
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let request = Request::new(
        ByteLength::new(PAGE),
        alignment,
        pages(6, 13),
        Some(ORIGIN),
        RamPurpose::Cell,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 3];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("fixture has a Cell page"),
        }
    };
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    spending.reserve(candidate, position, Fast).unwrap();
    spending.issue(position, Fast).unwrap();
    let mut material = None;
    unsafe { position.take(&mut material) }.unwrap();
    let material = material.unwrap();
    let backing = Box::leak(Box::new(Backing([MaybeUninit::uninit(); 4096])));
    let mapped = unsafe { MappedRange::new(material.physical(), &mut backing.0) }.unwrap();
    let storage = unsafe { MappedStorage::prepare(material, mapped) }
        .ok()
        .unwrap();
    let accesses = Box::leak(Box::new(grip::Pool::<1>::new()));
    let slot = Box::leak(Box::new(CellStorage::for_general(accesses).unwrap()));
    let private = slot.create_private(spending, storage, Fast).ok().unwrap();
    let cell = private.id();
    closing.unwrap().revoke().unwrap();
    spending.release().unwrap();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let position = Box::leak(Box::new(ObjectSlot::<CellObject>::new()));
    let returning = Box::leak(Box::new(CellReturn::new()));
    let object = private
        .publish_in(home.directory(), position, returning, Fast)
        .ok()
        .unwrap();

    let slots = Box::leak(Box::new(SlotStorage::<1>::new()));
    let slot = Box::leak(Box::new(FlatStorage::new(slots).unwrap()));
    let retirement = Box::leak(Box::new(FlatRetirement::new()));
    let (flat, issuer, delete, flat_home, flat_position, flat_object) = slot
        .publish_test_owner::<4>(
            PageCount::new(1),
            PageSize::new(PAGE).unwrap(),
            retirement,
            Fast,
        )
        .unwrap();
    let window = PageRange::new(PageOffset::new(0), PageOffset::new(1)).unwrap();
    let flat_funding = crate::utils::allocator::fund_pend_pool::<FlatPermit>();
    let grant = |right| {
        let receiver = Box::leak(Box::new(HoldingSlot::new()));
        issuer
            .issue(
                &flat,
                RootSupply::new(flat_funding.supply, receiver),
                window,
                right,
                Fast,
            )
            .unwrap()
            .0
    };
    let hold = grant(FlatRight::Hold);
    let request = Box::leak(Box::new(SlotRequest::new()));
    let at = PageOffset::new(0);
    let hold_request = request
        .prepare(
            SlotOperation::hold_shared(
                flat.id(),
                at,
                hold.reference(),
                object.publication_id(),
                cell,
            ),
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_shared(at, &object, cell, hold, hold_request, Fast)
        .unwrap();
    hold_request
        .acknowledge(hold_request.receipt().unwrap().unwrap())
        .unwrap();
    let current = grant(FlatRight::Maintain);
    let successor = grant(FlatRight::Maintain);
    let request = Box::leak(Box::new(CareRequest::new()));
    let ticket = request
        .prepare(
            &flat,
            held,
            CareMode::ReadWrite,
            current,
            successor.reference(),
            Fast,
        )
        .unwrap();
    ticket.accept(&flat, held, successor, Fast).unwrap();
    let maintenance = ticket.begin(&flat, held, current, Fast).unwrap();
    assert_eq!(
        unsafe { maintenance.advance(&flat, held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { maintenance.advance(&flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    let before = Boundary {
        held,
        maintenance,
        after: None,
    };
    let receiver = Box::leak(Box::new(CareZero::new()));
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(1)).unwrap();
    let funding = crate::utils::allocator::fund_pend_pool::<CellPermit>();
    let physical = Box::leak(Box::new(HoldingSlot::new()));
    let (authority, _) = object
        .issue_access(
            RootSupply::new(funding.supply, physical),
            bytes,
            receiver.access_request(maintenance),
            Fast,
        )
        .unwrap();
    let access = receiver
        .prepare(
            &flat,
            CareSlice {
                held,
                round: maintenance,
                after: None,
                control: current,
                authority,
                range: bytes,
            },
            Fast,
        )
        .unwrap();
    receiver
        .cancel(&flat, held, maintenance, access, Fast)
        .unwrap();
    authority.release().unwrap();
    funding
        .root(&object, authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    funding.finish();
    let after = Boundary {
        after: Some(access),
        ..before
    };
    assert_eq!(
        unsafe { maintenance.advance(&flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: after.after })
    );
    // ContentIndex below deliberately tests retained historical identities.
    // Settle the generating Ordinary instance without keeping live authority.
    receiver.acknowledge(access).unwrap();
    let release = grant(FlatRight::Release);
    ticket
        .release(
            &flat,
            held,
            maintenance,
            after.after,
            current,
            release,
            returning,
            Fast,
        )
        .unwrap();
    let crate::basis::care::CareRequestState::Done(released) = ticket.observe().unwrap() else {
        panic!("original maintenance result");
    };
    ticket.acknowledge(released).unwrap();
    for grant in [hold, current, successor, release] {
        grant.release().unwrap();
        flat_funding
            .root(&flat_object, grant.pend_id())
            .reclaim(Fast)
            .unwrap();
    }
    flat_funding.finish();
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    flat_object.revoke(Fast).unwrap();
    assert_eq!(flat_object.advance(Fast).unwrap(), ObjectProgress::Detached);
    let returned = flat_position.returned().unwrap().unwrap();
    let _ = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    flat_home.begin_close().unwrap();
    assert!((0..16).any(|_| flat_home.advance_close(Fast).unwrap() == CloseProgress::Retired));

    object.revoke(Fast).unwrap();
    assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
    let returned = position.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let mut material = None;
    unsafe { returning.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    receipt.finish(Fast).unwrap();
    receipt.acknowledge().unwrap();
    let source = crate::basis::hold::ConversionSource {
        held,
        round: maintenance,
        after: after.after,
        request: ticket,
        control: current,
    };
    (before, after, source)
}

#[test]
fn history_search_respects_budget_and_keeps_a_foreign_cursor_intact() {
    use crate::utils::identity::treaty::Generation;
    let slot = Box::leak(Box::new(
        FlatStorage::new(Box::leak(Box::new(SlotStorage::<1>::new()))).unwrap(),
    ));
    let first = Generation::next(None).unwrap();
    let original = FlatId::at(slot, first);
    let replacement = FlatId::at(slot, Generation::next(Some(first)).unwrap());
    let index = |id| {
        Box::leak(Box::new(ContentStorage::<17>::new()))
            .table(id)
            .unwrap()
    };
    let earlier = index(original);
    let later = index(replacement);
    let mut cursor = None;
    assert_eq!(
        earlier.discover(&mut cursor, NonZeroUsize::MAX, Phase::Living),
        Ok(ContentHistoryDiscovery::More)
    );
    let saved = cursor.expect("sixteen prepaid positions examined");
    assert_eq!(saved.position(), 16);
    assert_eq!(
        later.discover(&mut cursor, NonZeroUsize::MIN, Phase::Living),
        Err(ContentError::Scope)
    );
    assert_eq!(cursor, Some(saved));
    assert_eq!(
        earlier.discover(&mut cursor, NonZeroUsize::MIN, Phase::Retiring),
        Ok(ContentHistoryDiscovery::End)
    );
    assert_eq!(cursor, None);
    assert_eq!(
        later.discover(&mut cursor, NonZeroUsize::MIN, Phase::Living),
        Ok(ContentHistoryDiscovery::More)
    );
    assert_eq!(cursor.unwrap().position(), 1);
}

#[test]
fn decisions_preserve_original_boundaries_and_history_across_reuse() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<12>();
        let (before, after, _) = boundaries();
        let storage = Box::leak(Box::new(ContentStorage::<2>::new()));
        let mut index = storage.table(before.held.flat()).unwrap();
        let mut data = Data::empty();
        let stable = |boundary: Boundary| CarePhase::Quiescent {
            after: boundary.after,
        };
        let version = Version::new(5).unwrap();
        let first = Spec {
            boundary: before,
            action: Action::Restore(version),
        };
        // Equal local keys from another Cell cannot be re-scoped by
        // presenting a matching last-use token to a different round.
        let (foreign, other, _) = boundaries();
        assert_ne!(other.after.unwrap().cell(), after.after.unwrap().cell());
        let wrong = Boundary {
            after: other.after,
            ..before
        };
        assert_eq!(
            with_turn(|turn| data
                .plan_prepare(
                    &index,
                    turn,
                    before.held,
                    Phase::Living,
                    stable(wrong),
                    Spec {
                        boundary: wrong,
                        ..first
                    },
                )
                .err()),
            Some(ContentError::Scope)
        );
        assert!(!data.has_pending());
        assert!(index.is_empty());
        // The evidence role follows the action. Restore and Resume share
        // a role but their exact terms must never become interchangeable.
        let evidence = |action| {
            let terms = Spec { action, ..first };
            assert_eq!(terms.boundary.held.flat(), before.held.flat());
            terms
        };
        let restore = evidence(first.action);
        let resume = evidence(Action::Resume(version));
        assert_eq!(restore.evidence_role(), ContentEvidenceRole::Accepted);
        assert_eq!(resume.evidence_role(), ContentEvidenceRole::Accepted);
        assert_ne!(restore, resume);
        assert_eq!(
            evidence(Action::Preserve(version)).evidence_role(),
            ContentEvidenceRole::Saved
        );
        assert_eq!(
            evidence(Action::Discard).evidence_role(),
            ContentEvidenceRole::Discarded
        );
        let (id, first_proof, first_revoker) =
            publish_prepared(&mut index, &mut data, Phase::Living, first);
        let foreign_id = id.local().in_scope(foreign.held.flat());
        assert_ne!(id, foreign_id);
        assert_eq!(
            index.inspect(foreign_id, Phase::Living),
            Err(ContentError::Scope)
        );
        data.forget(index.scope(), foreign_id);
        assert_eq!(data.pending(index.scope()), Some(id));
        let pending = index.inspect(id, Phase::Living).unwrap();
        assert_eq!(pending.spec, first);
        assert_eq!(pending.state, DecisionState::Prepared);
        let mut cursor = None;
        let ContentHistoryDiscovery::Found(first_found) = index
            .discover(&mut cursor, NonZeroUsize::MIN, Phase::Living)
            .unwrap()
        else {
            panic!("discover the originally retained preparation")
        };
        assert_eq!(first_found, pending);
        assert_eq!(
            index.discover(&mut cursor, NonZeroUsize::MIN, Phase::Living),
            Ok(ContentHistoryDiscovery::End)
        );
        assert_eq!(cursor, None);
        assert_eq!(
            index.acknowledge(pending, Phase::Living),
            Err(ContentError::Busy)
        );
        assert_eq!(
            with_turn(|turn| data
                .plan_prepare(
                    &index,
                    turn,
                    before.held,
                    Phase::Living,
                    stable(before),
                    first
                )
                .err()),
            Some(ContentError::Busy)
        );
        let bound = index.evidence(id, Phase::Living).unwrap();
        assert_eq!(
            with_proof(&first_proof, |held, proof| {
                let authorize = bound.resolve(held, proof, after, stable(after)).unwrap();
                authorize(&index, &data, Phase::Living, CareResult::Opened).err()
            }),
            Some(ContentError::Scope)
        );
        first_revoker.revoke().unwrap();
        assert_eq!(
            with_proof(&first_proof, |held, proof| bound
                .resolve(held, proof, after, stable(after))
                .err()),
            Some(ContentError::Pend(pend::Error::Revoked))
        );
        with_turn(|turn| {
            let plan = data
                .plan_cancel(&index, turn, before.held, before)
                .unwrap()
                .unwrap();
            data.publish_cancel(&mut index, turn, before, plan);
        });
        let cancelled = index.inspect(id, Phase::Living).unwrap();
        assert_eq!(cancelled.spec, first);
        assert_eq!(cancelled.state, DecisionState::Cancelled);
        assert_eq!(
            index.evidence(id, Phase::Living).err(),
            Some(ContentError::Action)
        );

        let second = Spec {
            boundary: after,
            ..first
        };
        let (restored, restored_proof, _) =
            publish_prepared(&mut index, &mut data, Phase::Living, second);
        assert_eq!(index.inspect(restored, Phase::Living).unwrap().spec, second);
        assert!(matches!(
            index.evidence(restored, Phase::Retiring),
            Err(ContentError::Action)
        ));
        let bound = index.evidence(restored, Phase::Living).unwrap();
        let (unrelated, revoker) = issue(second, |_, _| {});
        assert_eq!(
            with_proof(&unrelated, |held, proof| bound
                .resolve(held, proof, after, stable(after))
                .err()),
            Some(ContentError::Pend(pend::Error::Receiver))
        );
        revoker.revoke().unwrap();
        assert_eq!(
            with_proof(&first_proof, |held, proof| bound
                .resolve(held, proof, after, stable(after))
                .err()),
            Some(ContentError::Pend(pend::Error::Receiver))
        );
        assert_eq!(
            with_proof(&restored_proof, |held, proof| {
                let authorize = bound.resolve(held, proof, after, stable(after)).unwrap();
                authorize(&index, &data, Phase::Living, CareResult::Released).err()
            }),
            Some(ContentError::Action)
        );
        with_proof(&restored_proof, |held, proof| {
            let authorize = bound.resolve(held, proof, after, stable(after)).unwrap();
            let plan = authorize(&index, &data, Phase::Living, CareResult::Opened).unwrap();
            data.publish_commit(&mut index, TurnScope::new(held), after, plan);
        });
        let publication = Publication {
            decision: restored,
            version,
        };
        assert_eq!(data.publication(index.scope()), Some(publication));
        let opened = index.inspect(restored, Phase::Living).unwrap();
        assert_eq!(opened.state, DecisionState::Restored(publication));
        // The old confirmation remains readable, but closing cannot reverse
        // a published Restore or re-enable its spent evidence.
        assert_eq!(index.inspect(restored, Phase::Retiring), Ok(opened));
        assert_eq!(
            index.evidence(restored, Phase::Living).err(),
            Some(ContentError::Action)
        );
        let wrong_version = Version::new(version.get() + 1).unwrap();
        let invalid_preserve = Spec {
            boundary: after,
            action: Action::Preserve(wrong_version),
        };
        assert_eq!(
            with_turn(|turn| data
                .plan_prepare(
                    &index,
                    turn,
                    before.held,
                    Phase::Living,
                    stable(after),
                    invalid_preserve,
                )
                .err()),
            Some(ContentError::Action)
        );
        assert_eq!(
            Action::Preserve(version).admit(Phase::Retiring, data.publication),
            Ok(CareResult::Released)
        );

        let resume = Spec {
            boundary: after,
            action: Action::Resume(version),
        };
        assert_eq!(
            with_turn(|turn| data
                .plan_prepare(
                    &index,
                    turn,
                    before.held,
                    Phase::Living,
                    stable(after),
                    resume
                )
                .err()),
            Some(ContentError::Capacity)
        );
        assert_eq!(index.acknowledge(cancelled, Phase::Living), Ok(None));
        let (resumed, resume_proof, _) =
            publish_prepared(&mut index, &mut data, Phase::Living, resume);
        assert_ne!(resumed, id);
        let ContentHistoryDiscovery::Found(reissued) = index
            .discover(&mut cursor, NonZeroUsize::MIN, Phase::Living)
            .unwrap()
        else {
            panic!("the original index slot has been reused")
        };
        assert_eq!(reissued.id, resumed);
        assert_eq!(reissued.state, DecisionState::Prepared);
        assert_eq!(
            index.acknowledge(cancelled, Phase::Living),
            Err(ContentError::Gone)
        );
        assert_eq!(
            index.inspect(resumed, Phase::Retiring).unwrap().state,
            DecisionState::Cancelled
        );
        // A closing observation cannot discharge or rewrite the outstanding
        // preparation. Even an exact replay of the earlier observation fails.
        assert_eq!(
            index.acknowledge(reissued, Phase::Retiring),
            Err(ContentError::Scope)
        );
        assert_eq!(data.pending(index.scope()), Some(resumed));
        assert!(matches!(
            index.evidence(resumed, Phase::Retiring),
            Err(ContentError::Action)
        ));
        // A copied Slot link and equal version cannot authorize a different
        // original publication. The history still owns the actual binding.
        let unrelated = Data {
            publication: Some(
                Publication {
                    decision: id,
                    version,
                }
                .local(index.scope()),
            ),
            prepared: Some(resumed.local()),
        };
        assert_eq!(
            with_turn(|turn| unrelated.plan_cancel(&index, turn, after.held, after).err()),
            Some(ContentError::Scope)
        );
        let bound = index.evidence(resumed, Phase::Living).unwrap();
        assert_eq!(
            with_proof(&resume_proof, |held, proof| {
                let authorize = bound.resolve(held, proof, after, stable(after)).unwrap();
                authorize(&index, &data, Phase::Retiring, CareResult::Opened).err()
            }),
            Some(ContentError::Action)
        );
        // Retirement cancels Resume for observers, but a failed replacement
        // must leave the original link intact until a slot is actually free.
        let discard = Spec {
            boundary: after,
            action: Action::Discard,
        };
        assert_eq!(
            with_turn(|turn| data
                .plan_prepare(
                    &index,
                    turn,
                    before.held,
                    Phase::Retiring,
                    stable(after),
                    discard
                )
                .err()),
            Some(ContentError::Capacity)
        );
        assert_eq!(data.pending(index.scope()), Some(resumed));
        assert_eq!(data.publication(index.scope()), Some(publication));
        assert_eq!(index.acknowledge(opened, Phase::Retiring), Ok(None));
        assert_eq!(data.pending(index.scope()), Some(resumed));
        assert_eq!(
            with_turn(|turn| data
                .plan_prepare(
                    &index,
                    turn,
                    before.held,
                    Phase::Living,
                    stable(after),
                    discard
                )
                .err()),
            Some(ContentError::Action)
        );
        let (discarded, discard_proof, _) =
            publish_prepared(&mut index, &mut data, Phase::Retiring, discard);
        // Replacement settles the old link. Its later acknowledgement
        // cannot clear this Slot's new decision or change the publication.
        let old = index.inspect(resumed, Phase::Retiring).unwrap();
        assert_eq!(old.state, DecisionState::Cancelled);
        assert_eq!(index.acknowledge(old, Phase::Retiring), Ok(None));
        assert_eq!(data.pending(index.scope()), Some(discarded));
        assert_eq!(data.publication(index.scope()), Some(publication));
        let bound = index.evidence(discarded, Phase::Retiring).unwrap();
        assert_eq!(
            with_proof(&resume_proof, |held, proof| bound
                .resolve(held, proof, after, stable(after))
                .err()),
            Some(ContentError::Pend(pend::Error::Receiver))
        );
        with_proof(&discard_proof, |held, proof| {
            let authorize = bound.resolve(held, proof, after, stable(after)).unwrap();
            let plan = authorize(&index, &data, Phase::Retiring, CareResult::Released).unwrap();
            data.publish_commit(&mut index, TurnScope::new(held), after, plan);
        });
        assert_eq!(
            index.inspect(discarded, Phase::Retiring).unwrap().state,
            DecisionState::Discarded
        );
        assert_eq!(data.publication(index.scope()), Some(publication));
        let result = index.inspect(discarded, Phase::Retiring).unwrap();
        assert_eq!(index.acknowledge(result, Phase::Retiring), Ok(None));
        assert!(index.is_empty());

        // Only an opening cancelled by the gate still needs its exact Slot.
        let mut candidate = Data::empty();
        let (id, _, _) = publish_prepared(&mut index, &mut candidate, Phase::Living, first);
        let cancelled = index.inspect(id, Phase::Retiring).unwrap();
        assert_eq!(cancelled.state, DecisionState::Cancelled);
        assert_eq!(
            index.acknowledge(cancelled, Phase::Retiring),
            Ok(Some(before.held))
        );
        candidate.forget(index.scope(), id);
        assert!(!candidate.has_pending());
        assert!(index.is_empty());
    })
    .join()
    .unwrap();
}

fn issue(
    spec: Spec,
    commit: impl for<'held> FnOnce(&mut TurnAccess<'held>, IssueId),
) -> (Evidence, consent::Revoker<FlatId, Spec>) {
    let source = spec.boundary.held.flat();
    let funding = Box::leak(Box::new(crate::utils::allocator::fund_pend_pool()));
    let issuer = Box::leak(Box::new(ContentEvidenceIssue::new()))
        .claim(funding.supply)
        .unwrap();
    let receiver = Box::leak(Box::new(ContentEvidenceReceiver::new()))
        .claim()
        .unwrap();
    let offer = issuer.fixture_offer(source, [spec]).unwrap();
    let consent = receiver.consent(offer, 0, source, spec, Fast).unwrap();
    let owner = Box::leak(Box::new(crate::basis::pend::Root::new()));
    let gate = Box::leak(Box::new(crate::basis::pend::DistributionGate::new()));
    let generation = crate::utils::identity::treaty::Generation::FIRST;
    gate.open(generation);
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    owner.plan(&mut plan);
    issuer.plan(offer, &[consent], &mut plan).unwrap();
    let [receipt] = plan
        .acquire(Fast, |held| {
            let prepared = issuer
                .preflight(held, offer, source, [spec], [consent])
                .unwrap();
            let origin = owner.publish(held, gate, generation).unwrap();
            origin.fixture_found(held, 1, |held, group| {
                prepared
                    .publish_founding(held, group, |held, id, _| commit(held, id))
                    .0
            })
        })
        .unwrap();
    receiver.read(receipt).unwrap().unwrap()
}

fn with_turn<R>(f: impl for<'turn> FnOnce(TurnScope<'turn>) -> R) -> R {
    let mut work = TurnWorkspace::<1>::new();
    let lock = crate::utils::sync::treaty::TurnLock::new(());
    let mut plan = work.plan();
    plan.insert(&lock).unwrap();
    plan.acquire(Fast, |held| f(TurnScope::new(held))).unwrap()
}

fn publish_prepared(
    index: &mut ContentIndex,
    data: &mut Data,
    phase: Phase,
    spec: Spec,
) -> (DecisionId, Evidence, consent::Revoker<FlatId, Spec>) {
    let mut id = None;
    let (proof, revoke) = issue(spec, |held, issue| {
        let turn = TurnScope::new(held);
        let stable = CarePhase::Quiescent {
            after: spec.boundary.after,
        };
        let plan = data
            .plan_prepare(index, turn, spec.boundary.held, phase, stable, spec)
            .unwrap();
        id = Some(
            data.publish_prepared(index, turn, spec.boundary.held, plan, issue)
                .id,
        )
    });
    (id.unwrap(), proof, revoke)
}

fn with_proof<R>(
    proof: &Evidence,
    operation: impl for<'turn> FnOnce(&mut TurnAccess<'turn>, &Evidence) -> R,
) -> R {
    let mut workspace = TurnWorkspace::<{ consent::RECEIPT_TURNS }>::new();
    let mut pins = [const { None }; consent::RECEIPT_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    proof.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| operation(held, proof)).unwrap()
}
