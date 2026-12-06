use core::{mem::MaybeUninit, num::NonZeroUsize};
use std::boxed::Box;

use limen_treaty::model::{
    Alignment, ByteLength, ByteOffset, ByteRange, PageCount, PageOffset, PageRange, PageSize,
};

use crate::{
    basis::{
        cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        cell::{
            AccessStorage, CellObject, CellPermit, CellReturn, CellSlot, MaintenanceMode,
            MaintenancePhase,
        },
        flat::MaintenanceSlice,
        flat::{
            FlatPermit, FlatRetirement, FlatRight, FlatSlot, HoldingOperation, HoldingRequest,
            HoldingStorage, RetirementProgress,
        },
        flat::{MaintenanceRequest, MaintenanceZero},
        pend::{
            HoldingSlot, RootSupply,
            initial::{Initial as InitialPend, InitialSpend},
        },
    },
    entry::boot::{
        Boot, Regions,
        tests::{describe, image, organization::retired, range},
    },
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{
                AllocationConstruction, Config, Initial, LookupObservation, MappedStorage,
                RamPurpose, RegionOrigin, Request, Search,
            },
        },
        platform::{firmware::treaty::map::FirmwareMap, handoff::Descriptions},
        sync::treaty::{TurnMode::Fast, TurnWorkspace},
    },
};

use super::index::ContentIndex;
use super::*;
use crate::basis::flat::FlatTurn;

// Use actual generated Holding, maintenance and access identities from the
// existing Ordinary path. The independently exercised subject is the content
// decision state machine, not an authorized Recoverable Flat publication.
fn boundaries() -> (ContentBoundary, ContentBoundary) {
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
    let accesses = Box::leak(Box::new(AccessStorage::<1>::new()));
    let slot = Box::leak(Box::new(CellSlot::for_ordinary(accesses).unwrap()));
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

    let holdings = Box::leak(Box::new(HoldingStorage::<1>::new()));
    let slot = Box::leak(Box::new(FlatSlot::new(holdings).unwrap()));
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
    let flat_funding = crate::metal::memory::allocator::fund_pend_pool::<FlatPermit>();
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
    let request = Box::leak(Box::new(HoldingRequest::new()));
    let at = PageOffset::new(0);
    let hold_request = request
        .prepare(
            HoldingOperation::HoldShared {
                target: flat.id(),
                at,
                hold: hold.reference(),
                publication: object.publication_id(),
                cell,
            },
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
    let request = Box::leak(Box::new(MaintenanceRequest::new()));
    let ticket = flat
        .prepare_maintenance(
            held,
            MaintenanceMode::ReadWrite,
            current,
            successor.reference(),
            request,
            Fast,
        )
        .unwrap();
    flat.accept_maintenance(held, ticket, successor, Fast)
        .unwrap();
    let maintenance = flat.begin_maintenance(held, ticket, current, Fast).unwrap();
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Quiescent { after: None })
    );
    let before = ContentBoundary {
        held,
        maintenance,
        after: None,
    };
    let receiver = Box::leak(Box::new(MaintenanceZero::new()));
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(1)).unwrap();
    let funding = crate::metal::memory::allocator::fund_pend_pool::<CellPermit>();
    let physical = Box::leak(Box::new(HoldingSlot::new()));
    let (authority, _) = object
        .issue_access(
            RootSupply::new(funding.supply, physical),
            bytes,
            receiver.access_request(maintenance),
            Fast,
        )
        .unwrap();
    let access = flat
        .prepare_zero(
            MaintenanceSlice {
                held,
                round: maintenance,
                after: None,
                control: current,
                authority,
                range: bytes,
            },
            receiver,
            Fast,
        )
        .unwrap();
    flat.cancel_zero(held, maintenance, access, receiver, Fast)
        .unwrap();
    authority.release().unwrap();
    funding
        .root(&object, authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    funding.finish();
    let after = ContentBoundary {
        after: Some(access),
        ..before
    };
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Quiescent { after: after.after })
    );
    // ContentIndex below deliberately tests retained historical identities.
    // Settle the generating Ordinary instance without keeping live authority.
    receiver.acknowledge(access).unwrap();
    let release = grant(FlatRight::Release);
    flat.release_maintained(
        held,
        maintenance,
        after.after,
        ticket,
        current,
        release,
        returning,
        Fast,
    )
    .unwrap();
    let crate::basis::flat::MaintenanceRequestState::Done(released) = ticket.observe().unwrap()
    else {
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
    (before, after)
}

#[test]
fn decisions_preserve_original_boundaries_and_history_across_reuse() {
    std::thread::spawn(|| {
        crate::metal::processor::executor::local::supply::<12>();
        let (before, after) = boundaries();
        let storage = Box::leak(Box::new(ContentStorage::<2>::new()));
        let mut index = ContentIndex::new(before.held.flat, storage).unwrap();
        let mut holding = ContentHolding::candidate();
        let stable = |boundary: ContentBoundary| MaintenancePhase::Quiescent {
            after: boundary.after,
        };
        let version = ContentVersion::new(5).unwrap();
        let first = ContentSpec {
            boundary: before,
            action: ContentAction::Restore(version),
        };
        let (id, first_proof, first_revoker) =
            publish_prepared(&mut index, &mut holding, Phase::Open, first);
        let pending = index.replay(id, first, Phase::Open).unwrap();
        assert_eq!(pending.state, ContentState::Prepared);
        let ContentHistoryDiscovery::Found {
            decision: first_found,
            next,
        } = index
            .discover(None, NonZeroUsize::MIN, Phase::Open)
            .unwrap()
        else {
            panic!("discover the originally retained preparation")
        };
        assert_eq!(first_found, pending);
        assert_eq!(
            index.discover(Some(next), NonZeroUsize::MIN, Phase::Open),
            Ok(ContentHistoryDiscovery::Complete)
        );
        assert_eq!(
            index.acknowledge(pending, Phase::Open),
            Err(ContentError::Busy)
        );
        assert_eq!(
            with_turn(|turn| index
                .plan_prepare(
                    turn,
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(before),
                    first
                )
                .err()),
            Some(ContentError::Busy)
        );
        let bound = index.evidence(id, Phase::Open).unwrap();
        assert_eq!(
            resolve(bound, &first_proof, |_, verified| index
                .plan_commit(
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(after),
                    after,
                    id,
                    ContentExit::Open,
                    verified,
                )
                .err())
            .unwrap(),
            Some(ContentError::Scope)
        );
        first_revoker.revoke().unwrap();
        assert_eq!(
            resolve(bound, &first_proof, |_, _| ()).err(),
            Some(ContentError::Pend(pend::Error::Revoked))
        );
        with_turn(|turn| {
            let plan = index
                .plan_cancel(turn, before.held, &holding, before)
                .unwrap()
                .unwrap();
            index.publish_cancel(turn, before.held, &mut holding, plan);
        });
        let cancelled = index.replay(id, first, Phase::Open).unwrap();
        assert_eq!(cancelled.state, ContentState::Cancelled);

        let second = ContentSpec {
            boundary: after,
            ..first
        };
        let (restored, restored_proof, _) =
            publish_prepared(&mut index, &mut holding, Phase::Open, second);
        assert_eq!(
            index.replay(restored, first, Phase::Open),
            Err(ContentError::Scope)
        );
        assert!(matches!(
            index.evidence(restored, Phase::Shutting),
            Err(ContentError::Action)
        ));
        let bound = index.evidence(restored, Phase::Open).unwrap();
        let (unrelated, revoker) = issue(second, |_, _| {});
        assert_eq!(
            resolve(bound, &unrelated, |_, _| ()).err(),
            Some(ContentError::Pend(pend::Error::Receiver))
        );
        revoker.revoke().unwrap();
        assert_eq!(
            resolve(bound, &first_proof, |_, _| ()).err(),
            Some(ContentError::Pend(pend::Error::Receiver))
        );
        assert_eq!(
            resolve(bound, &restored_proof, |_, verified| index
                .plan_commit(
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(after),
                    after,
                    restored,
                    ContentExit::Release,
                    verified,
                )
                .err())
            .unwrap(),
            Some(ContentError::Action)
        );
        resolve(bound, &restored_proof, |turn, verified| {
            let plan = index
                .plan_commit(
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(after),
                    after,
                    restored,
                    ContentExit::Open,
                    verified,
                )
                .unwrap();
            index.publish_commit(turn, before.held, &mut holding, plan);
        })
        .unwrap();
        let publication = ContentPublication {
            decision: restored,
            version,
        };
        assert_eq!(
            holding.disposition(),
            ContentDisposition::Resident(publication)
        );
        let opened = index.replay(restored, second, Phase::Open).unwrap();
        assert_eq!(opened.state, ContentState::Restored(publication));
        let wrong_version = ContentVersion::new(version.get() + 1).unwrap();
        let invalid_preserve = ContentSpec {
            boundary: after,
            action: ContentAction::Preserve(wrong_version),
        };
        assert_eq!(
            with_turn(|turn| index
                .plan_prepare(
                    turn,
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(after),
                    invalid_preserve,
                )
                .err()),
            Some(ContentError::Action)
        );
        assert_eq!(
            admit_action(
                Phase::Shutting,
                holding.disposition(),
                ContentAction::Preserve(version),
            ),
            Ok(ContentExit::Release)
        );

        let resume = ContentSpec {
            boundary: after,
            action: ContentAction::Resume(version),
        };
        assert_eq!(
            with_turn(|turn| index
                .plan_prepare(
                    turn,
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(after),
                    resume
                )
                .err()),
            Some(ContentError::Capacity)
        );
        index.acknowledge(cancelled, Phase::Open).unwrap();
        let (resumed, resume_proof, _) =
            publish_prepared(&mut index, &mut holding, Phase::Open, resume);
        assert_ne!(resumed, id);
        let ContentHistoryDiscovery::Found {
            decision: reissued, ..
        } = index
            .discover(None, NonZeroUsize::MIN, Phase::Open)
            .unwrap()
        else {
            panic!("the original index slot has been reused")
        };
        assert_eq!(reissued.id, resumed);
        assert_eq!(reissued.state, ContentState::Prepared);
        assert_eq!(
            index.acknowledge(cancelled, Phase::Open),
            Err(ContentError::Gone)
        );
        assert_eq!(
            index.inspect(resumed, Phase::Shutting).unwrap().state,
            ContentState::Cancelled
        );
        let bound = index.evidence(resumed, Phase::Open).unwrap();
        assert_eq!(
            resolve(bound, &resume_proof, |_, verified| index
                .plan_commit(
                    before.held,
                    &holding,
                    Phase::Shutting,
                    stable(after),
                    after,
                    resumed,
                    ContentExit::Open,
                    verified,
                )
                .err())
            .unwrap(),
            Some(ContentError::Action)
        );
        index.acknowledge(opened, Phase::Shutting).unwrap();
        holding.forget(opened.id);
        assert_eq!(holding.prepared, Some(resumed));
        let discard = ContentSpec {
            boundary: after,
            action: ContentAction::Discard,
        };
        assert_eq!(
            with_turn(|turn| index
                .plan_prepare(
                    turn,
                    before.held,
                    &holding,
                    Phase::Open,
                    stable(after),
                    discard
                )
                .err()),
            Some(ContentError::Action)
        );
        let (discarded, discard_proof, _) =
            publish_prepared(&mut index, &mut holding, Phase::Shutting, discard);
        let bound = index.evidence(discarded, Phase::Shutting).unwrap();
        assert_eq!(
            resolve(bound, &resume_proof, |_, _| ()).err(),
            Some(ContentError::Pend(pend::Error::Receiver))
        );
        resolve(bound, &discard_proof, |turn, verified| {
            let plan = index
                .plan_commit(
                    before.held,
                    &holding,
                    Phase::Shutting,
                    stable(after),
                    after,
                    discarded,
                    ContentExit::Release,
                    verified,
                )
                .unwrap();
            index.publish_commit(turn, before.held, &mut holding, plan);
        })
        .unwrap();
        assert_eq!(
            index.inspect(discarded, Phase::Shutting).unwrap().state,
            ContentState::Discarded
        );
        assert_eq!(
            holding.disposition(),
            ContentDisposition::Resident(publication)
        );
        for id in [resumed, discarded] {
            let result = index.inspect(id, Phase::Shutting).unwrap();
            index.acknowledge(result, Phase::Shutting).unwrap();
        }
        assert!(index.is_empty());
    })
    .join()
    .unwrap();
}

fn issue(
    spec: ContentSpec,
    commit: impl for<'held> FnOnce(&mut TurnAccess<'held>, IssueId),
) -> (
    ContentEvidence,
    consent::Revoker<FlatId, ContentEvidencePermit>,
) {
    let (source, [permit]) = ContentEvidencePermit::terms(spec);
    let funding = Box::leak(Box::new(crate::metal::memory::allocator::fund_pend_pool()));
    let issuer = Box::leak(Box::new(ContentEvidenceIssue::new()))
        .claim(funding.supply)
        .unwrap();
    let receiver = Box::leak(Box::new(ContentEvidenceReceiver::new()))
        .claim()
        .unwrap();
    let offer = issuer.offer(source, [permit]).unwrap();
    let consent = receiver.consent(offer, 0, source, permit, Fast).unwrap();
    let owner = Box::leak(Box::new(crate::basis::pend::Root::new()));
    let gate = Box::leak(Box::new(crate::basis::pend::DistributionGate::new()));
    let generation = crate::metal::identity::treaty::Generation::FIRST;
    gate.open(generation);
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    owner.plan(&mut plan);
    issuer.plan(offer, &[consent], &mut plan).unwrap();
    let [receipt] = plan
        .acquire(Fast, |held| {
            let candidate = owner.candidate(held).unwrap();
            issuer
                .preflight(held, offer, source, [permit], [consent])
                .unwrap()
                .publish(candidate, |held, id, [root]| {
                    let origin = owner.publish(held, gate, generation).unwrap();
                    assert!(origin == candidate);
                    origin.attach_first(held, root);
                    commit(held, id);
                })
                .0
        })
        .unwrap();
    receiver.read(receipt).unwrap().unwrap()
}

fn with_turn<R>(f: impl for<'turn> FnOnce(FlatTurn<'turn>) -> R) -> R {
    let mut work = TurnWorkspace::<1>::new();
    let lock = crate::metal::sync::treaty::TurnLock::new(());
    let mut plan = work.plan();
    plan.insert(&lock).unwrap();
    plan.acquire(Fast, |held| f(FlatTurn::new(held))).unwrap()
}

fn publish_prepared(
    index: &mut ContentIndex,
    holding: &mut ContentHolding,
    phase: Phase,
    spec: ContentSpec,
) -> (
    ContentDecisionId,
    ContentEvidence,
    consent::Revoker<FlatId, ContentEvidencePermit>,
) {
    let mut id = None;
    let (proof, revoke) = issue(spec, |held, issue| {
        let turn = FlatTurn::new(held);
        let stable = MaintenancePhase::Quiescent {
            after: spec.boundary.after,
        };
        let plan = index
            .plan_prepare(turn, spec.boundary.held, holding, phase, stable, spec)
            .unwrap();
        id = Some(index.publish_prepared(turn, spec.boundary.held, holding, plan, issue))
    });
    (id.unwrap(), proof, revoke)
}

fn resolve<R>(
    binding: ContentEvidenceBinding,
    proof: &ContentEvidence,
    operation: impl for<'held> FnOnce(FlatTurn<'held>, ResolvedContentEvidence<'held>) -> R,
) -> Result<R, ContentError> {
    let mut workspace = TurnWorkspace::<{ consent::RECEIPT_TURNS }>::new();
    let mut pins = [const { None }; consent::RECEIPT_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    proof.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        let turn = FlatTurn::new(held);
        binding.resolve(held, proof).map(|p| operation(turn, p))
    })
    .unwrap()
}
