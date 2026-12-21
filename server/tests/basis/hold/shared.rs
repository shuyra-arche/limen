//! Shared Cell custody and ordinary Flat placement with actual source material.
use super::{
    ATTRIBUTES, Alignment, Box, ByteLength, Fast, InitialPend, InitialSpend, LookupObservation,
    Mapped, MappedRange, MaybeUninit, PAGE, Request, Search, begin_flat_maintenance, begin_return,
    flat_retirement, flat_slot, pages, slot_request, source,
};
use crate::{
    basis::{
        cage::{CageStorage, CloseProgress, ObjectProgress, ObjectRoots, ObjectSlot, Published},
        care::{
            CareMode, CareOutcome, CarePhase, CareRequest, CareRequestState, CareResult, CareSlice,
            CareZero,
        },
        hold::{
            self, Flat, FlatIssuer, FlatPermit, FlatRight, HeldAt, RetirementProgress,
            SlotOperation, SlotResult,
        },
        material::{
            CellObject, CellPermit, CellReturn, CellStorage, Error as CellError, Rights,
            direct::ByteRequest, grip,
        },
        pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply},
    },
    utils::{
        allocator::treaty::{AllocationConstruction, MappedStorage, RamPurpose},
        sync::local,
    },
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{ByteOffset, PageCount, PageSize},
};

fn grant(
    flat: &Flat,
    issuer: &FlatIssuer,
    supply: &'static PendPool<FlatPermit>,
    range: PageRange,
    right: FlatRight,
) -> HoldingAccess<FlatPermit> {
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    issuer
        .issue(flat, RootSupply::new(supply, receiver), range, right, Fast)
        .unwrap()
        .0
}

fn placement<const DELETE: bool>() {
    local::supply::<16>();
    let (allocator, allowance) = source(&mut None, 8 * PAGE);
    let before = allowance.balance().unwrap();
    let spend = Box::leak(Box::new(InitialSpend::for_cells()));
    let mut spending = None;
    let mut closing = None;
    let length = ByteLength::new(PAGE);
    let alignment = Alignment::new(PAGE).unwrap();
    unsafe {
        spend.publish_initial(
            &allowance,
            length,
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
        length,
        alignment,
        pages(6, 13),
        Some(ATTRIBUTES),
        RamPurpose::Cell,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 3];
    let mut lookup = allocator.lookup(request, None, &mut observations).unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("ordinary Cell allocation"),
        }
    };
    let construction = Box::leak(Box::new(AllocationConstruction::new()));
    let allocation = spending.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(spending.issue(construction, Fast), Ok(allocation));
    let mut material = None;
    unsafe { construction.take(&mut material) }.unwrap();
    let material = material.unwrap();
    let physical = material.physical();
    let mapped = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
    let mapping = unsafe { MappedRange::new(physical, &mut mapped.0[..PAGE as usize]) }.unwrap();
    let material = unsafe { MappedStorage::prepare(material, mapping) }
        .ok()
        .unwrap();
    let accesses = Box::leak(Box::new(grip::Pool::<1>::new()));
    let slot = Box::leak(Box::new(CellStorage::for_general(accesses).unwrap()));
    let private = slot.create_private(spending, material, Fast).ok().unwrap();
    let id = private.id();
    closing.unwrap().revoke().unwrap();
    spending.release().unwrap();

    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let position: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
    let first: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let object = private
        .publish_in(home.directory(), position, first, Fast)
        .ok()
        .unwrap();
    let old_publication = object.publication_id();
    assert_eq!(first.reservation(), Ok(Some(id)));
    object.revoke(Fast).unwrap();
    assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
    let original = position.returned().unwrap().unwrap();
    let private = original.take().unwrap().into_private(Fast).ok().unwrap();
    original.retire(Fast).unwrap();
    assert_eq!(first.reservation(), Ok(None));

    let object = private
        .publish_in(home.directory(), position, returning, Fast)
        .ok()
        .unwrap();
    assert!(old_publication != object.publication_id());
    assert_eq!(returning.reservation(), Ok(Some(id)));
    let pages = PageCount::new(1);
    let granule = PageSize::new(PAGE).unwrap();
    let at = PageOffset::new(0);
    let range = at
        .range(limen_treaty::model::PageCount::new(pages.get()))
        .unwrap();
    let flat_home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let left_position = Box::leak(Box::new(ObjectSlot::with_roots(Box::leak(Box::new(
        ObjectRoots::<6>::new(),
    )))));
    let right_position = Box::leak(Box::new(ObjectSlot::with_roots(Box::leak(Box::new(
        ObjectRoots::<4>::new(),
    )))));
    let (left, issuer, left_object, left_delete) = flat_slot::<1>()
        .publish_supervised(
            flat_home.directory(),
            left_position,
            pages,
            granule,
            flat_retirement(),
            Fast,
        )
        .unwrap();
    let (right, right_issuer, right_object, right_delete) = flat_slot::<1>()
        .publish_supervised(
            flat_home.directory(),
            right_position,
            pages,
            granule,
            flat_retirement(),
            Fast,
        )
        .unwrap();
    let flat_funding = crate::utils::allocator::fund_pend_pool::<FlatPermit>();
    let supply = flat_funding.supply;
    let original_capacity = flat_funding.records.capacity().unwrap();
    let hold = grant(&left, &issuer, supply, range, FlatRight::Hold);
    let transfer = grant(&left, &issuer, supply, range, FlatRight::Transfer);
    let select = grant(&left, &issuer, supply, range, FlatRight::Select);
    let target_hold = grant(&right, &right_issuer, supply, range, FlatRight::Hold);
    let release = grant(&right, &right_issuer, supply, range, FlatRight::Release);
    let operation = |at, publication| {
        SlotOperation::hold_shared(left.id(), at, hold.reference(), publication, id)
    };
    let stale = slot_request()
        .prepare(operation(at, old_publication), Fast)
        .unwrap();
    assert_eq!(
        left.hold_shared(at, &object, id, hold, stale, Fast),
        Err(hold::Error::Scope)
    );
    stale.cancel().unwrap();
    let outside = PageOffset::new(1);
    let rejected = slot_request()
        .prepare(operation(outside, object.publication_id()), Fast)
        .unwrap();
    assert_eq!(
        left.hold_shared(outside, &object, id, hold, rejected, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(rejected.receipt(), Ok(None));
    rejected.cancel().unwrap();
    assert_eq!(returning.reservation(), Ok(Some(id)));
    assert_eq!(left.inspect(at), Ok(None));

    let request = slot_request()
        .prepare(operation(at, object.publication_id()), Fast)
        .unwrap();
    let held = left
        .hold_shared(at, &object, id, hold, request, Fast)
        .unwrap();
    assert_eq!(left.inspect(at).unwrap().unwrap().cell, id);
    let duplicate = slot_request()
        .prepare(operation(at, object.publication_id()), Fast)
        .unwrap();
    assert_eq!(
        left.hold_shared(at, &object, id, hold, duplicate, Fast),
        Err(hold::Error::Cell(CellError::Access))
    );
    duplicate.cancel().unwrap();
    for holding in check_maintenance(&left, &issuer, &object, held, range, supply) {
        holding.release().unwrap();
        flat_funding
            .root(&left_object, holding.pend_id())
            .reclaim(Fast)
            .unwrap();
    }

    // Preparation retains the exact Cell, not a second physical holding.
    let consumer = Box::leak(Box::new(ByteRequest::new()));
    let funding = crate::utils::allocator::fund_pend_pool::<CellPermit>();
    let physical_grant = Box::leak(Box::new(HoldingSlot::new()));
    let byte = ByteOffset::new(0).range(ByteLength::new(1)).unwrap();
    let access_request = grip::Spec::for_direct_bytes(consumer, Rights::READ);
    let (physical_holding, _) = object
        .issue_access(
            RootSupply::new(funding.supply, physical_grant),
            byte,
            access_request,
            Fast,
        )
        .unwrap();
    let preparation = Box::leak(Box::new(grip::Palm::new()));
    let access = left
        .select_shared(
            held,
            select,
            physical_holding,
            byte,
            access_request,
            preparation,
            Fast,
        )
        .unwrap();

    let movement = slot_request()
        .prepare(
            SlotOperation::transfer(
                held,
                transfer.reference(),
                right.id(),
                at,
                target_hold.reference(),
            ),
            Fast,
        )
        .unwrap();
    let moved = left
        .transfer(held, &right, at, transfer, target_hold, movement, Fast)
        .unwrap();
    assert_eq!(left.inspect(at), Ok(None));
    assert_eq!(right.inspect(at).unwrap().unwrap().cell, id);
    assert_eq!(returning.reservation(), Ok(Some(id)));
    // No source Slot remains. The original arguments still replay the
    // committed move, but a new target, coordinate or holding cannot.
    for (to, start, send, receive) in [
        (&left, at, transfer, target_hold),
        (&right, outside, transfer, target_hold),
        (&right, at, select, target_hold),
        (&right, at, transfer, hold),
    ] {
        assert_eq!(
            left.transfer(held, to, start, send, receive, movement, Fast),
            Err(hold::Error::Scope)
        );
    }
    assert_eq!(
        left.transfer(held, &right, at, transfer, target_hold, movement, Fast),
        Ok(moved)
    );
    let completed = movement.receipt().unwrap().unwrap();
    assert_eq!(completed.result, SlotResult::Transferred(moved));
    assert_eq!(
        movement.acknowledge(request.receipt().unwrap().unwrap()),
        Err(hold::Error::Scope)
    );
    movement.acknowledge(completed).unwrap();

    assert_eq!(preparation.observe(), Ok(Some(access)));
    let stale = Box::leak(Box::new(grip::Palm::new()));
    assert!(
        left.select_shared(
            held,
            select,
            physical_holding,
            byte,
            access_request,
            stale,
            Fast,
        )
        .is_err()
    );
    assert_eq!(stale.observe(), Ok(None));
    physical_holding.release().unwrap();
    funding
        .root(&object, physical_holding.pend_id())
        .reclaim(Fast)
        .unwrap();
    funding.finish();

    // The original root and directory may disappear before physical release.
    // An unaccepted preparation does not retain the original branch.
    object.revoke(Fast).unwrap();
    assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
    let original = position.returned().unwrap().unwrap();
    let custody = original.take().unwrap();
    assert_eq!(custody.id(), id);
    let (custody, error) = custody.into_private(Fast).err().unwrap();
    assert_eq!(error, CellError::Access);
    let (custody, error) = custody.release(Fast).err().unwrap();
    assert_eq!(error, CellError::Access);
    assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
    original.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    assert_eq!(
        left.hold_shared(at, &object, id, hold, request, Fast),
        Ok(held)
    );
    assert_eq!(
        left.hold_shared(at, &object, id, select, request, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(
        left.hold_private(at, &mut None, id, hold, request, Fast),
        Err(hold::Error::Scope)
    );
    let receipt = request.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, SlotResult::Held(held));
    request.acknowledge(receipt).unwrap();

    left.begin_delete(left_delete, Fast).unwrap();
    assert_eq!(
        left.advance_retirement(left_delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    left_delete
        .acknowledge(left_delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    if DELETE {
        right.begin_delete(right_delete, Fast).unwrap();
        assert_eq!(
            right.advance_retirement(right_delete, Fast),
            Ok(RetirementProgress::OriginalReturn(id))
        );
        assert_eq!(right_delete.receiver().observe(), Ok(None));
    } else {
        let operation = |receiver| SlotOperation::release(moved, release.reference(), receiver);
        let wrong = slot_request().prepare(operation(first), Fast).unwrap();
        assert_eq!(
            right.release(moved, first, release, wrong, Fast),
            Err(hold::Error::Cell(CellError::Scope))
        );
        wrong.cancel().unwrap();
        assert_eq!(right.inspect(at).unwrap().unwrap().cell, id);
        let request = slot_request().prepare(operation(returning), Fast).unwrap();
        right
            .release(moved, returning, release, request, Fast)
            .unwrap();
        assert_eq!(
            right.release(moved, first, release, request, Fast),
            Err(hold::Error::Scope)
        );
        assert_eq!(
            right.release(moved, returning, release, request, Fast),
            Ok(())
        );
        assert_eq!(returning.observe(), Ok(Some(id)));
        request
            .acknowledge(request.receipt().unwrap().unwrap())
            .unwrap();
        right.begin_delete(right_delete, Fast).unwrap();
    }
    assert_eq!(right.inspect(at), Ok(None));
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(returning.observe(), Ok(Some(id)));
    assert_eq!(
        right.advance_retirement(right_delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    right_delete
        .acknowledge(right_delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();

    let mut retired = None;
    let original_return = custody.placed_return().unwrap();
    assert_eq!(
        unsafe { original_return.retire(id, &mut retired, Fast) },
        Err(CellError::Access)
    );
    assert!(retired.is_none());
    let mut cursor = original_return.closed_accesses(id).unwrap();
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
    assert_eq!(preparation.observe(), Ok(None));
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    unsafe { original_return.retire(id, &mut retired, Fast) }.unwrap();
    let receipt = begin_return(retired.unwrap());
    let refunded = receipt.finish(Fast).unwrap();
    assert_eq!(refunded.allocation, allocation);
    assert_eq!(refunded.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    // Logical deletion and actual Cell refund do not reclaim the original
    // authorization supply. Settle each root through its own Cage publication.
    for (object, grants) in [
        (&left_object, &[hold, transfer, select][..]),
        (&right_object, &[target_hold, release][..]),
    ] {
        for &holding in grants {
            holding.release().unwrap();
            flat_funding
                .root(object, holding.pend_id())
                .reclaim(Fast)
                .unwrap();
        }
    }
    assert_eq!(flat_funding.records.capacity().unwrap(), original_capacity);
    flat_funding.finish();
    for (object, position) in [
        (&left_object, &*left_position),
        (&right_object, &*right_position),
    ] {
        object.revoke(Fast).unwrap();
        assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
        let returned = position.returned().unwrap().unwrap();
        let _ = returned.take().unwrap();
        returned.retire(Fast).unwrap();
    }
    flat_home.begin_close().unwrap();
    assert!((0..16).any(|_| flat_home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

#[inline(never)]
fn check_maintenance(
    flat: &Flat,
    issuer: &FlatIssuer,
    object: &Published<CellObject>,
    held: HeldAt,
    window: PageRange,
    supply: &'static PendPool<FlatPermit>,
) -> [HoldingAccess<FlatPermit>; 2] {
    let current = grant(flat, issuer, supply, window, FlatRight::Maintain);
    let successor = grant(flat, issuer, supply, window, FlatRight::Maintain);
    let bytes = ByteOffset::new(0).range(ByteLength::new(8)).unwrap();
    let consumer = Box::leak(Box::new(ByteRequest::new()));
    let funding = crate::utils::allocator::fund_pend_pool::<CellPermit>();
    let ordinary_slot = Box::leak(Box::new(HoldingSlot::new()));
    let (ordinary, _) = object
        .issue_access(
            RootSupply::new(funding.supply, ordinary_slot),
            bytes,
            grip::Spec::for_direct_bytes(consumer, Rights::WRITE),
            Fast,
        )
        .unwrap();
    let (ticket, round) = begin_flat_maintenance(
        flat,
        held,
        CareMode::ReadWrite,
        current,
        successor,
        Box::leak(Box::new(CareRequest::new())),
    );
    // Reacquiring a maintenance cursor observes the same Cell-owned pass.
    let mut first = round.accesses(flat, held, Fast).unwrap();
    let mut second = round.accesses(flat, held, Fast).unwrap();
    assert_eq!(first.advance(Fast), Ok(grip::Step::More));
    assert_eq!(second.advance(Fast), Ok(grip::Step::End));
    assert_eq!(
        unsafe { round.advance(flat, held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(first.advance(Fast), Err(CellError::Access));
    assert_eq!(
        unsafe { round.advance(flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    let zero: &'static CareZero = Box::leak(Box::new(CareZero::new()));
    let slot = Box::leak(Box::new(HoldingSlot::new()));
    let request = zero.access_request(round);
    let (grant, revoke) = object
        .issue_access(RootSupply::new(funding.supply, slot), bytes, request, Fast)
        .unwrap();
    let slice = |authority, after| CareSlice {
        held,
        round,
        after,
        control: current,
        authority,
        range: bytes,
    };
    assert_eq!(
        zero.prepare(flat, slice(ordinary, None), Fast),
        Err(hold::Error::Cell(CellError::Scope))
    );
    let input = Box::leak(Box::new(grip::Palm::new()));
    assert_eq!(
        input.prepare(grant, bytes, request, Fast),
        Err(CellError::Access)
    );
    assert_eq!(input.observe(), Ok(None));
    // A live successor has consented, but does not control the original round.
    assert_eq!(
        zero.prepare(
            flat,
            CareSlice {
                control: successor,
                ..slice(grant, None)
            },
            Fast
        ),
        Err(hold::Error::Cell(CellError::Scope))
    );
    assert_eq!(zero.observe(), Ok(None));
    let access = zero.prepare(flat, slice(grant, None), Fast).unwrap();
    assert_eq!(
        zero.accept(flat, held, round, access, successor, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(zero.observe(), Ok(Some(access)));
    revoke.revoke().unwrap();
    assert!(
        zero.accept(flat, held, round, access, current, Fast)
            .is_err()
    );
    assert_eq!(zero.observe(), Ok(Some(access)));
    let original = round.receiver(flat, held, access, Fast).unwrap();
    assert_eq!(original.recover(access, Fast), Ok(CareOutcome::Cancelled));
    assert_eq!(zero.cancel(flat, held, round, access, Fast), Ok(()));
    assert_eq!(
        zero.finish(flat, held, round, access, Fast),
        Err(hold::Error::Conflict)
    );
    zero.acknowledge(access).unwrap();
    grant.release().unwrap();
    funding.root(object, grant.pend_id()).reclaim(Fast).unwrap();
    ordinary.release().unwrap();
    funding
        .root(object, ordinary.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(
        unsafe { round.advance(flat, held, Fast) },
        Ok(CarePhase::Quiescent {
            after: Some(access)
        })
    );

    let (grant, revoke) = object
        .issue_access(RootSupply::new(funding.supply, slot), bytes, request, Fast)
        .unwrap();
    // The cancelled original already consumed the old after boundary.
    assert_eq!(
        zero.prepare(flat, slice(grant, None), Fast),
        Err(hold::Error::Cell(CellError::Access))
    );
    assert_eq!(zero.observe(), Ok(None));
    let cleared = zero
        .prepare(flat, slice(grant, Some(access)), Fast)
        .unwrap();
    // A delayed cancellation cannot withdraw a replacement on the same
    // receiver, even with the same controller and maintenance round.
    assert_ne!(cleared, access);
    assert_eq!(
        zero.cancel(flat, held, round, access, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(zero.observe(), Ok(Some(cleared)));
    zero.accept(flat, held, round, cleared, current, Fast)
        .unwrap();
    grant.release().unwrap();
    let sweep = revoke.revoke().unwrap();
    assert!(funding.root(object, grant.pend_id()).reclaim(Fast).is_err());
    assert!((0..16).any(|_| unsafe { original.advance_revocation(&sweep, Fast) }.unwrap()));
    assert_eq!(zero.receipt(cleared), Ok(Some(CareOutcome::Completed)));
    assert_eq!(zero.observe(), Ok(None));
    assert_eq!(
        zero.cancel(flat, held, round, cleared, Fast),
        Err(hold::Error::Conflict)
    );
    assert_eq!(zero.acknowledge(access), Err(hold::Error::Scope));
    zero.finish(flat, held, round, cleared, Fast).unwrap();
    zero.acknowledge(cleared).unwrap();
    funding.root(object, grant.pend_id()).reclaim(Fast).unwrap();
    assert_eq!(
        unsafe { round.advance(flat, held, Fast) },
        Ok(CarePhase::Quiescent {
            after: Some(cleared)
        })
    );
    ticket
        .open(flat, held, round, Some(cleared), current, Fast)
        .unwrap();
    let CareRequestState::Done(receipt) = ticket.observe().unwrap() else {
        panic!("original maintenance completion");
    };
    assert_eq!(receipt.result, CareResult::Opened);
    ticket.acknowledge(receipt).unwrap();
    funding.finish();
    [current, successor]
}

#[test]
fn shared_cell_can_leave_both_flats_after_the_original_cage_retires() {
    std::thread::spawn(placement::<false>).join().unwrap();
    std::thread::spawn(placement::<true>).join().unwrap();
}
