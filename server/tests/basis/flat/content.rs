use core::mem::MaybeUninit;
use std::boxed::Box;

use limen_treaty::model::{
    Alignment, ByteLength, ByteOffset, ByteRange, PageCount, PageOffset, PageRange, PageSize,
};

use crate::{
    basis::{
        cell::{
            AccessStorage, CellConstruction, CellSlot, MaintenanceAccess, MaintenanceMode,
            MaintenanceRequest, MaintenanceSlice,
        },
        flat::{
            FlatRetirement, FlatRight, FlatSlot, HoldingOperation, HoldingRequest, HoldingStorage,
        },
        pend::{Initial as InitialPend, PendSpace, RootSlot},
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
        platform::{boot::handoff::Descriptions, firmware::treaty::map::FirmwareMap},
        sync::treaty::TurnMode::Fast,
    },
};

use super::*;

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
    let initial = Box::leak(Box::new(PendSpace::for_cells()));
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
    let construction = Box::leak(Box::new(CellConstruction::new()));
    let accesses = Box::leak(Box::new(AccessStorage::<1>::new()));
    let slot = Box::leak(Box::new(CellSlot::for_cells(accesses).unwrap()));
    let cell = construction
        .publish(slot, spending, storage, Fast)
        .ok()
        .unwrap();

    let holdings = Box::leak(Box::new(HoldingStorage::<1>::new()));
    let slot = Box::leak(Box::new(FlatSlot::new(holdings).unwrap()));
    let retirement = Box::leak(Box::new(FlatRetirement::new()));
    let (flat, issuer, _) = slot
        .publish(
            PageCount::new(1),
            PageSize::new(PAGE).unwrap(),
            retirement,
            Fast,
        )
        .unwrap();
    let at = PageOffset::new(0);
    let window = PageRange::new(at, PageOffset::new(1)).unwrap();
    let hold = issuer
        .issue(
            &flat,
            Box::leak(Box::new(RootSlot::new())),
            window,
            FlatRight::Hold,
            Fast,
        )
        .unwrap()
        .0;
    let holding_request = Box::leak(Box::new(HoldingRequest::new()));
    let holding_ticket = holding_request
        .prepare(
            HoldingOperation::Hold {
                target: flat.id(),
                at,
                hold: hold.reference(),
                construction,
                cell,
            },
            Fast,
        )
        .unwrap();
    let held = flat
        .hold(at, construction, cell, hold, holding_ticket, Fast)
        .unwrap();
    let control = || {
        let receiver = Box::leak(Box::new(RootSlot::new()));
        issuer
            .issue(&flat, receiver, window, FlatRight::Maintain, Fast)
            .unwrap()
            .0
    };
    let current = control();
    let successor = control();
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
    let receiver = Box::leak(Box::new(MaintenanceAccess::new()));
    let access = flat
        .prepare_zero(
            MaintenanceSlice {
                held,
                round: maintenance,
                after: None,
                control: current,
                authority: construction,
                range: ByteRange::new(ByteOffset::new(0), ByteOffset::new(1)).unwrap(),
            },
            receiver,
            Fast,
        )
        .unwrap();
    flat.cancel_zero(held, maintenance, access, receiver, Fast)
        .unwrap();
    let after = ContentBoundary {
        after: Some(access),
        ..before
    };
    assert_eq!(
        unsafe { flat.advance_maintenance(held, maintenance, Fast) },
        Ok(MaintenancePhase::Quiescent { after: after.after })
    );
    (before, after)
}

#[test]
fn decisions_preserve_original_boundaries_and_history_across_reuse() {
    std::thread::spawn(|| {
        crate::metal::processor::executor::local::supply::<6>();
        let (before, after) = boundaries();
        let storage = Box::leak(Box::new(ContentStorage::<2>::new()));
        let mut index = ContentIndex::new(before.held.flat, storage).unwrap();
        let mut holding = ContentHolding::candidate(before.held);
        let stable = |boundary: ContentBoundary| MaintenancePhase::Quiescent {
            after: boundary.after,
        };
        let version = ContentVersion::new(5).unwrap();
        let first = ContentSpec {
            boundary: before,
            action: ContentAction::Restore(version),
        };
        let plan = index
            .plan_prepare(&holding, Phase::Open, stable(before), first)
            .unwrap();
        let id = index.publish_prepared(&mut holding, plan);
        let pending = index.replay(id, first, Phase::Open).unwrap();
        assert_eq!(pending.state, ContentState::Prepared);
        assert_eq!(
            index.acknowledge(pending, Phase::Open),
            Err(ContentError::Busy)
        );
        assert_eq!(
            index
                .plan_prepare(&holding, Phase::Open, stable(before), first)
                .err(),
            Some(ContentError::Busy)
        );
        assert_eq!(
            index
                .plan_commit(
                    &holding,
                    Phase::Open,
                    stable(after),
                    after,
                    id,
                    ContentExit::Open
                )
                .err(),
            Some(ContentError::Scope)
        );
        let plan = index.plan_cancel(&holding, before).unwrap().unwrap();
        index.publish_cancel(&mut holding, plan);
        let cancelled = index.replay(id, first, Phase::Open).unwrap();
        assert_eq!(cancelled.state, ContentState::Cancelled);

        let second = ContentSpec {
            boundary: after,
            ..first
        };
        let plan = index
            .plan_prepare(&holding, Phase::Open, stable(after), second)
            .unwrap();
        let restored = index.publish_prepared(&mut holding, plan);
        assert_eq!(
            index.replay(restored, first, Phase::Open),
            Err(ContentError::Scope)
        );
        assert_eq!(
            index
                .plan_commit(
                    &holding,
                    Phase::Open,
                    stable(after),
                    after,
                    restored,
                    ContentExit::Release
                )
                .err(),
            Some(ContentError::Action)
        );
        let plan = index
            .plan_commit(
                &holding,
                Phase::Open,
                stable(after),
                after,
                restored,
                ContentExit::Open,
            )
            .unwrap();
        index.publish_commit(&mut holding, plan);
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
            index
                .plan_prepare(&holding, Phase::Open, stable(after), invalid_preserve)
                .err(),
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
            index
                .plan_prepare(&holding, Phase::Open, stable(after), resume)
                .err(),
            Some(ContentError::Capacity)
        );
        index.acknowledge(cancelled, Phase::Open).unwrap();
        let plan = index
            .plan_prepare(&holding, Phase::Open, stable(after), resume)
            .unwrap();
        let resumed = index.publish_prepared(&mut holding, plan);
        assert_ne!(resumed, id);
        assert_eq!(
            index.acknowledge(cancelled, Phase::Open),
            Err(ContentError::Gone)
        );
        assert_eq!(
            index.inspect(resumed, Phase::Shutting).unwrap().state,
            ContentState::Cancelled
        );
        assert_eq!(
            index
                .plan_commit(
                    &holding,
                    Phase::Shutting,
                    stable(after),
                    after,
                    resumed,
                    ContentExit::Open
                )
                .err(),
            Some(ContentError::Action)
        );
        index.acknowledge(opened, Phase::Shutting).unwrap();
        let discard = ContentSpec {
            boundary: after,
            action: ContentAction::Discard,
        };
        assert_eq!(
            index
                .plan_prepare(&holding, Phase::Open, stable(after), discard)
                .err(),
            Some(ContentError::Action)
        );
        let plan = index
            .plan_prepare(&holding, Phase::Shutting, stable(after), discard)
            .unwrap();
        let discarded = index.publish_prepared(&mut holding, plan);
        let plan = index
            .plan_commit(
                &holding,
                Phase::Shutting,
                stable(after),
                after,
                discarded,
                ContentExit::Release,
            )
            .unwrap();
        index.publish_commit(&mut holding, plan);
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
