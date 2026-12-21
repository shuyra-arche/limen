use super::{
    ATTRIBUTES, Alignment, Allocator, Box, ByteLength, Error, Fast, InitialPend, InitialSpend,
    LookupObservation, Mapped, MappedRange, MaybeUninit, PAGE, PhysicalRange, Plot, Request,
    Search, TurnAcquireError, begin_flat_maintenance, begin_return, flat_retirement, flat_slot,
    pages, slot_request, source,
};
use crate::{
    basis::{
        cage::{
            CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectRoots, ObjectSlot,
            Published,
        },
        care::{CareMode, CarePhase, CareRequest, CareRequestState, CareResult},
        hold::{
            self, ConversionReceipt, ConversionSource, Flat, FlatConversion, FlatDelete,
            FlatIssuer, FlatObject, FlatPermit, FlatRight, HeldAt, SlotOperation,
        },
        material::{
            CellObject, CellPermit, CellReturn, CellStorage, Error as CellError, PrivateCell,
            Rights, direct::ByteRequest, grip,
        },
        pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply},
    },
    utils::{
        allocator::treaty::{
            AllocationConstruction, AllocationId, MappedStorage, RamPurpose, ReturnId,
        },
        sync::local,
    },
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{ByteOffset, ByteRange, PageCount, PageSize},
};

fn publish<const HOLDINGS: usize>(
    count: u64,
) -> (
    Flat,
    FlatIssuer,
    FlatDelete,
    CageOwner,
    &'static ObjectSlot<FlatObject<()>>,
    Published<FlatObject<()>>,
) {
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let roots = Box::leak(Box::new(ObjectRoots::<8>::new()));
    let position = Box::leak(Box::new(ObjectSlot::with_roots(roots)));
    let (flat, issuer, object, delete) = flat_slot::<HOLDINGS>()
        .publish_supervised(
            home.directory(),
            position,
            PageCount::new(count),
            PageSize::new(PAGE).unwrap(),
            flat_retirement(),
            Fast,
        )
        .unwrap();
    (flat, issuer, delete, home, position, object)
}

fn grant_flat(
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

fn close_flat(
    home: CageOwner,
    position: &'static ObjectSlot<FlatObject<()>>,
    object: Published<FlatObject<()>>,
) {
    object.revoke(Fast).unwrap();
    assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
    let returned = position.returned().unwrap().unwrap();
    let _ = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

fn cell_slot() -> &'static CellStorage {
    let accesses = Box::leak(Box::new(grip::Pool::<1>::new()));
    Box::leak(Box::new(CellStorage::for_general(accesses).unwrap()))
}

fn quiesce(
    flat: &Flat,
    held: HeldAt,
    control: HoldingAccess<hold::FlatPermit>,
    successor: HoldingAccess<hold::FlatPermit>,
) -> ConversionSource {
    let (request, round) = begin_flat_maintenance(
        flat,
        held,
        CareMode::ReadOnly,
        control,
        successor,
        Box::leak(Box::new(CareRequest::new())),
    );
    assert_eq!(
        unsafe { round.advance(flat, held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { round.advance(flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    ConversionSource {
        held,
        round,
        after: None,
        request,
        control,
    }
}

fn assert_converted(boundary: ConversionSource) {
    let CareRequestState::Done(receipt) = boundary.request.observe().unwrap() else {
        panic!("original maintenance receipt");
    };
    assert_eq!(receipt.held, boundary.held);
    assert_eq!(receipt.round, boundary.round);
    assert_eq!(receipt.after, boundary.after);
    assert_eq!(receipt.result, CareResult::Converted);
    boundary.request.acknowledge(receipt).unwrap();
}

fn allocation_at(
    source: &Allocator,
    original: AllocationId,
    physical: PhysicalRange,
) -> Option<(AllocationId, ReturnId)> {
    let region = source.region(original.region()).unwrap();
    region
        .state
        .acquire(|state| {
            let mut matches = (0..state.allocations.capacity())
                .filter_map(|slot| state.allocations.published_at(slot))
                .filter(|(_, record)| record.physical == physical);
            let result = matches
                .next()
                .map(|(key, record)| (AllocationId { key }, record.retirement));
            assert!(matches.next().is_none());
            result
        })
        .unwrap()
}

fn allocate(
    source: &'static Allocator,
    allowance: &super::Allowance,
    length: ByteLength,
) -> (Plot, super::Handle, super::Revoker) {
    let space = Box::leak(Box::new(InitialSpend::for_cells()));
    let mut spending = None;
    let mut closing = None;
    let alignment = Alignment::new(PAGE).unwrap();
    unsafe {
        space.publish_initial(
            allowance,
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
    let mut lookup = source.lookup(request, None, &mut observations).unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("consecutive pages for conversion"),
        }
    };
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    let id = spending.reserve(candidate, position, Fast).unwrap();
    assert_eq!(spending.issue(position, Fast), Ok(id));
    let mut material = None;
    unsafe { position.take(&mut material) }.unwrap();
    (material.unwrap(), spending, closing.unwrap())
}

fn refund(
    receiver: &'static CellReturn,
    expected: hold::SlotObservation,
    (allocation, id): (AllocationId, ReturnId),
) {
    let mut retired = None;
    unsafe { receiver.retire(expected.cell, &mut retired, Fast) }.unwrap();
    let receipt = begin_return(retired.unwrap());
    assert_eq!(receipt.id(), id);
    let completed = receipt.finish(Fast).unwrap();
    assert_eq!(completed.physical, expected.physical);
    assert_eq!(completed.allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(receiver.observe(), Ok(None));
}

// A private transfer is itself a request with an exact terminal receipt.
// Replaying the operation does not require reconstructing the consumed Cell.
fn place_private(
    flat: &Flat,
    at: PageOffset,
    mut private: Option<PrivateCell>,
    hold: HoldingAccess<hold::FlatPermit>,
) -> HeldAt {
    let id = private.as_ref().unwrap().id();
    let outside = PageOffset::new(u64::MAX);
    let rejected = slot_request()
        .prepare(
            SlotOperation::hold_private(flat.id(), outside, hold.reference(), id),
            Fast,
        )
        .unwrap();
    assert_eq!(
        flat.hold_private(outside, &mut private, id, hold, rejected, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(private.as_ref().unwrap().id(), id);
    assert_eq!(rejected.receipt(), Ok(None));
    rejected.cancel().unwrap();
    assert_eq!(flat.inspect(at), Ok(None));

    let request = slot_request()
        .prepare(
            SlotOperation::hold_private(flat.id(), at, hold.reference(), id),
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_private(at, &mut private, id, hold, request, Fast)
        .unwrap();
    assert!(private.is_none());
    assert_eq!(
        flat.hold_private(at, &mut private, id, hold, request, Fast),
        Ok(held)
    );
    assert!(private.is_none());
    request
        .acknowledge(request.receipt().unwrap().unwrap())
        .unwrap();
    held
}

fn round_trip<const NODES: usize, const HOLDINGS: usize>(remaining: Option<u32>) {
    local::supply::<NODES>();
    let (source, allowance) = source(&mut None, 8 * PAGE);
    let initial_balance = allowance.balance().unwrap();
    let (allocation, spending, close_spending) =
        allocate(source, &allowance, ByteLength::new(2 * PAGE));
    let id = allocation.id();
    let physical = allocation.physical();
    let initial_key = allocation_at(source, id, physical).unwrap();
    let mapped = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
    let mapping = unsafe { MappedRange::new(physical, &mut mapped.0) }.unwrap();
    let material = unsafe { MappedStorage::prepare(allocation, mapping) }
        .ok()
        .unwrap();
    let initial_slot = cell_slot();
    let private = initial_slot
        .create_private(spending, material, Fast)
        .ok()
        .unwrap();
    let original_cell = private.id();
    close_spending.revoke().unwrap();
    spending.release().unwrap();
    // Exercise the exact old shared grant, then restore the still-local
    // private disposition before assigning it to the converting Flat.
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let position = Box::leak(Box::new(ObjectSlot::<CellObject>::new()));
    let original_return = Box::leak(Box::new(CellReturn::new()));
    let object = private
        .publish_in(home.directory(), position, original_return, Fast)
        .ok()
        .unwrap();
    let consumer = Box::leak(Box::new(ByteRequest::new()));
    let request = grip::Spec::for_direct_bytes(consumer, Rights::READ);
    let byte_range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(1)).unwrap();
    let funding = crate::utils::allocator::fund_pend_pool::<CellPermit>();
    let grant = Box::leak(Box::new(HoldingSlot::new()));
    let (old, _) = object
        .issue_access(
            RootSupply::new(funding.supply, grant),
            byte_range,
            request,
            Fast,
        )
        .unwrap();
    // An unaccepted preparation is not a live authorization or a physical
    // disposition. It must nevertheless be cancelled before conversion.
    let pending: &'static grip::Palm = Box::leak(Box::new(grip::Palm::new()));
    let old_access = pending.prepare(old, byte_range, request, Fast).unwrap();
    old.release().unwrap();
    funding.root(&object, old.pend_id()).reclaim(Fast).unwrap();
    funding.finish();
    object.revoke(Fast).unwrap();
    assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
    let returned = position.returned().unwrap().unwrap();
    let private = returned.take().unwrap().into_private(Fast).ok().unwrap();
    returned.retire(Fast).unwrap();
    assert_eq!(original_return.reservation(), Ok(None));
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));

    let occupied = allowance.balance().unwrap();
    let (flat, issuer, delete, flat_home, flat_position, flat_object) = publish::<HOLDINGS>(2);
    let flat_funding = crate::utils::allocator::fund_pend_pool::<FlatPermit>();
    let supply = flat_funding.supply;
    let original_capacity = flat_funding.records.capacity().unwrap();
    let [start, cut, end] = [0, 1, 2].map(PageOffset::new);
    let window = PageRange::new(start, end).unwrap();
    let split_permit = grant_flat(&flat, &issuer, supply, window, FlatRight::Split);
    let merge_permit = grant_flat(&flat, &issuer, supply, window, FlatRight::Merge);
    let release = grant_flat(&flat, &issuer, supply, window, FlatRight::Release);
    let hold = grant_flat(&flat, &issuer, supply, window, FlatRight::Hold);
    let select = grant_flat(&flat, &issuer, supply, window, FlatRight::Select);
    let left_control = grant_flat(&flat, &issuer, supply, window, FlatRight::Maintain);
    let right_control = grant_flat(&flat, &issuer, supply, window, FlatRight::Maintain);
    let successor = grant_flat(&flat, &issuer, supply, window, FlatRight::Maintain);
    let held = place_private(&flat, start, Some(private), hold);
    let original_info = flat.inspect(start).unwrap().unwrap();
    assert_eq!(pending.observe(), Ok(Some(old_access)));
    let (maintenance_request, round) = begin_flat_maintenance(
        &flat,
        held,
        CareMode::ReadOnly,
        left_control,
        successor,
        Box::leak(Box::new(CareRequest::new())),
    );
    let boundary = ConversionSource {
        held,
        round,
        after: None,
        request: maintenance_request,
        control: left_control,
    };
    let outputs = [cell_slot(), cell_slot()];
    let split_receipt = Box::leak(Box::new(FlatConversion::new()));
    let returning = Box::leak(Box::new(CellReturn::new()));

    // Test the access barrier only when the conversion's own lock and
    // output capacities are sufficient. The other cases test those limits.
    if NODES >= 14 && HOLDINGS >= 2 {
        assert_eq!(
            flat.split(boundary, cut, outputs, split_permit, split_receipt, Fast),
            Err(hold::Error::Cell(CellError::Access))
        );
        assert_eq!(split_receipt.observe(), Ok(None));
        assert_eq!(flat.inspect(start), Ok(Some(original_info)));
        assert_eq!(allocation_at(source, id, physical), Some(initial_key));
        assert_eq!(allowance.balance(), Ok(occupied));
    }
    assert_eq!(pending.observe(), Ok(Some(old_access)));
    let mut cursor = round.accesses(&flat, held, Fast).unwrap();
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    assert_eq!(pending.observe(), Ok(None));
    assert_eq!(
        unsafe { round.advance(&flat, held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { round.advance(&flat, held, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );

    if let Some(budget) = remaining {
        flat.limit_slot_issues(budget);
    }
    let insufficient = NODES < 14 || HOLDINGS < 2 || remaining.is_some_and(|n| n < 2);
    let outcome = if insufficient {
        flat.split(boundary, cut, outputs, split_permit, split_receipt, Fast)
    } else {
        hold::interleave_split(
            &flat,
            boundary,
            cut,
            outputs,
            split_permit,
            split_receipt,
            Fast,
        )
    };
    if insufficient {
        let expected = if remaining.is_some() {
            hold::Error::Exhausted
        } else if NODES < 14 {
            hold::Error::Acquire(TurnAcquireError::Capacity)
        } else {
            hold::Error::Capacity
        };
        assert_eq!(outcome, Err(expected));
        assert_eq!(split_receipt.observe(), Ok(None));
        assert_eq!(flat.inspect(start), Ok(Some(original_info)));
        assert_eq!(allocation_at(source, id, physical), Some(initial_key));
        assert_eq!(allowance.balance(), Ok(occupied));
        boundary
            .request
            .release(
                &flat,
                held,
                boundary.round,
                None,
                left_control,
                release,
                returning,
                Fast,
            )
            .unwrap();
        let CareRequestState::Done(receipt) = maintenance_request.observe().unwrap() else {
            panic!("the rejected split still owed its original Care");
        };
        assert_eq!(receipt.held, held);
        assert_eq!(receipt.result, CareResult::Released);
        maintenance_request.acknowledge(receipt).unwrap();
        refund(returning, original_info, initial_key);
    } else {
        let split = outcome.unwrap();
        let ConversionReceipt::Split {
            original,
            outputs: split_outputs,
        } = split
        else {
            panic!("original split result");
        };
        assert_eq!(original, held);
        assert_converted(boundary);
        let mut previous_end = physical.start();
        let identities = split_outputs.map(|part| {
            assert_eq!(part.physical.start(), previous_end);
            previous_end = part.physical.end();
            assert_eq!(part.physical.length(), ByteLength::new(PAGE));
            assert_ne!(part.cell, original_cell);
            assert_ne!(part.held, held);
            assert_eq!(flat.inspect(part.held.start), Ok(Some(part)));
            let allocated = allocation_at(source, id, part.physical).unwrap();
            assert_ne!(allocated.0, id);
            assert_ne!(allocated.1, initial_key.1);
            allocated
        });
        assert_eq!(previous_end, physical.end());
        assert_eq!(allocation_at(source, id, physical), None);
        assert_ne!(identities[0].0, identities[1].0);
        assert_ne!(identities[0].1, identities[1].1);
        assert_eq!(allowance.balance(), Ok(occupied));

        let input = Box::leak(Box::new(grip::Palm::new()));
        assert!(
            flat.select_shared(
                split_outputs[0].held,
                select,
                old,
                byte_range,
                request,
                input,
                Fast,
            )
            .is_err()
        );
        assert_eq!(input.observe(), Ok(None));

        let left = quiesce(&flat, split_outputs[0].held, left_control, successor);
        let right = quiesce(&flat, split_outputs[1].held, right_control, successor);
        let merge_receipt = Box::leak(Box::new(FlatConversion::new()));
        let outcome = if NODES < 17 {
            flat.merge(
                [left, right],
                initial_slot,
                merge_permit,
                merge_receipt,
                Fast,
            )
        } else {
            hold::interleave_merge(
                &flat,
                [left, right],
                initial_slot,
                merge_permit,
                merge_receipt,
                Fast,
            )
        };
        if NODES < 17 {
            assert_eq!(
                outcome,
                Err(hold::Error::Acquire(TurnAcquireError::Capacity))
            );
            assert_eq!(merge_receipt.observe(), Ok(None));
            for ((part, boundary), key) in
                split_outputs.into_iter().zip([left, right]).zip(identities)
            {
                assert_eq!(flat.inspect(part.held.start), Ok(Some(part)));
                assert_eq!(allocation_at(source, id, part.physical), Some(key));
                boundary
                    .request
                    .release(
                        &flat,
                        boundary.held,
                        boundary.round,
                        None,
                        boundary.control,
                        release,
                        returning,
                        Fast,
                    )
                    .unwrap();
                refund(returning, part, key);
            }
        } else {
            let merged = outcome.unwrap();
            let ConversionReceipt::Merge { originals, output } = merged else {
                panic!("original merge result");
            };
            assert_eq!(originals, split_outputs.map(|part| part.held));
            assert_eq!(output.physical, physical);
            assert_eq!(output.range, window);
            assert_eq!(flat.inspect(cut), Ok(Some(output)));
            assert_ne!(output.cell, original_cell);
            assert_ne!(output.held, held);
            assert_ne!(output.held, split_outputs[0].held);
            assert_converted(left);
            assert_converted(right);
            assert_eq!(allowance.balance(), Ok(occupied));
            let key = allocation_at(source, id, physical).unwrap();
            assert_ne!(key.0, initial_key.0);
            assert_ne!(key.1, initial_key.1);
            for (part, previous) in split_outputs.into_iter().zip(identities) {
                assert_ne!(key.0, previous.0);
                assert_ne!(key.1, previous.1);
                assert_eq!(allocation_at(source, id, part.physical), None);
            }
            // The public projection carries both starts. Neither an altered
            // start nor a different generation at the same offset can clear
            // a result, even after the original output has been replaced.
            let mut wrong = split_outputs;
            wrong[1].held.start = start;
            assert_eq!(
                split_receipt.acknowledge(ConversionReceipt::Split {
                    original,
                    outputs: wrong
                }),
                Err(hold::Error::Scope)
            );
            wrong = split_outputs;
            wrong[0].held = output.held;
            assert_eq!(
                split_receipt.acknowledge(ConversionReceipt::Split {
                    original,
                    outputs: wrong
                }),
                Err(hold::Error::Scope)
            );
            assert_eq!(split_receipt.observe(), Ok(Some(split)));
            assert_eq!(
                merge_receipt.acknowledge(ConversionReceipt::Merge {
                    originals,
                    output: hold::SlotObservation { held, ..output }
                }),
                Err(hold::Error::Scope)
            );
            assert_eq!(merge_receipt.acknowledge(split), Err(hold::Error::Scope));
            assert_eq!(merge_receipt.observe(), Ok(Some(merged)));
            assert_eq!(
                flat.split(boundary, cut, outputs, split_permit, split_receipt, Fast),
                Ok(split)
            );
            // The original slots and maintenance requests are gone. Replay
            // must still reject each changed input, output or holding.
            for (input, point, slots, grant) in [
                (boundary, start, outputs, split_permit),
                (boundary, cut, [outputs[1], outputs[0]], split_permit),
                (boundary, cut, outputs, merge_permit),
                (
                    ConversionSource {
                        control: right_control,
                        ..boundary
                    },
                    cut,
                    outputs,
                    split_permit,
                ),
                (
                    ConversionSource {
                        request: left.request,
                        ..boundary
                    },
                    cut,
                    outputs,
                    split_permit,
                ),
                (
                    ConversionSource {
                        after: Some(old_access),
                        ..boundary
                    },
                    cut,
                    outputs,
                    split_permit,
                ),
                (
                    ConversionSource {
                        round: right.round,
                        ..boundary
                    },
                    cut,
                    outputs,
                    split_permit,
                ),
            ] {
                assert_eq!(
                    flat.split(input, point, slots, grant, split_receipt, Fast),
                    Err(hold::Error::Conflict),
                );
            }
            for (inputs, slot, grant) in [
                ([right, left], initial_slot, merge_permit),
                ([left, right], outputs[0], merge_permit),
                ([left, right], initial_slot, split_permit),
            ] {
                assert_eq!(
                    flat.merge(inputs, slot, grant, merge_receipt, Fast),
                    Err(hold::Error::Conflict),
                );
            }
            assert_eq!(
                flat.merge(
                    [left, right],
                    initial_slot,
                    merge_permit,
                    merge_receipt,
                    Fast
                ),
                Ok(merged)
            );
            assert_eq!(flat.inspect(start), Ok(Some(output)));
            assert_eq!(allowance.balance(), Ok(occupied));
            let release_ticket = slot_request()
                .prepare(
                    SlotOperation::release(output.held, release.reference(), returning),
                    Fast,
                )
                .unwrap();
            flat.release(output.held, returning, release, release_ticket, Fast)
                .unwrap();
            refund(returning, output, key);
            release_ticket
                .acknowledge(release_ticket.receipt().unwrap().unwrap())
                .unwrap();
            assert_eq!(merge_receipt.observe(), Ok(Some(merged)));
            merge_receipt.acknowledge(merged).unwrap();
        }
        assert_eq!(split_receipt.observe(), Ok(Some(split)));
        split_receipt.acknowledge(split).unwrap();
        assert_eq!(split_receipt.acknowledge(split), Err(hold::Error::Scope));
        assert_eq!(
            flat.split(boundary, cut, outputs, split_permit, split_receipt, Fast),
            Err(hold::Error::Gone)
        );
    }
    assert_eq!(allowance.balance(), Ok(initial_balance));
    assert!(matches!(
        source.finish_return(initial_key.1, Fast),
        Err(Error::Stale)
    ));
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    for authority in [
        split_permit,
        merge_permit,
        release,
        hold,
        select,
        left_control,
        right_control,
        successor,
    ] {
        authority.release().unwrap();
        flat_funding
            .root(&flat_object, authority.pend_id())
            .reclaim(Fast)
            .unwrap();
    }
    assert_eq!(flat_funding.records.capacity().unwrap(), original_capacity);
    flat_funding.finish();
    close_flat(flat_home, flat_position, flat_object);
}

#[test]
fn split_rejects_insufficient_turns_or_holding_capacity_before_mutation() {
    std::thread::spawn(|| round_trip::<13, 2>(None))
        .join()
        .unwrap();
    std::thread::spawn(|| round_trip::<17, 1>(None))
        .join()
        .unwrap();
}

#[test]
fn flat_conversion_retains_original_results_and_exact_refunds() {
    std::thread::spawn(|| round_trip::<14, 2>(None))
        .join()
        .unwrap();
    std::thread::spawn(|| round_trip::<17, 2>(None))
        .join()
        .unwrap();
}

#[test]
fn replacement_charges_every_output_before_consuming_any_slot() {
    for remaining in [0, 1, 3] {
        // Two issues for Split, a third for Merge. The last legal issue
        // must still allow replay, Release and retirement.
        std::thread::spawn(move || round_trip::<17, 2>(Some(remaining)))
            .join()
            .unwrap();
    }
}

#[test]
fn multiway_conversion_preserves_order_and_refunds_the_original_source() {
    std::thread::spawn(|| {
        local::supply::<18>();
        let (allocator, allowance) = source(&mut None, 8 * PAGE);
        let before = allowance.balance().unwrap();
        let (allocation, spending, revoke) =
            allocate(allocator, &allowance, ByteLength::new(4 * PAGE));
        let physical = allocation.physical();
        let allocation_id = allocation.id();

        #[repr(align(4096))]
        struct FourPages([MaybeUninit<u8>; 4 * PAGE as usize]);
        let mapped = Box::leak(Box::new(FourPages(
            [MaybeUninit::uninit(); 4 * PAGE as usize],
        )));
        let mapped = unsafe { MappedRange::new(physical, &mut mapped.0) }.unwrap();
        let material = unsafe { MappedStorage::prepare(allocation, mapped) }
            .ok()
            .unwrap();
        let original_slot = cell_slot();
        let private = original_slot
            .create_private(spending, material, Fast)
            .ok()
            .unwrap();
        let original_cell = private.id();
        revoke.revoke().unwrap();
        spending.release().unwrap();
        let occupied = allowance.balance().unwrap();

        let (flat, issuer, delete, flat_home, flat_position, flat_object) = publish::<3>(4);
        let flat_funding = crate::utils::allocator::fund_pend_pool::<FlatPermit>();
        let supply = flat_funding.supply;
        let original_capacity = flat_funding.records.capacity().unwrap();
        let [start, first, third, end] = [0, 1, 3, 4].map(PageOffset::new);
        let full = PageRange::new(start, end).unwrap();
        let hold = grant_flat(&flat, &issuer, supply, full, FlatRight::Hold);
        let split = grant_flat(&flat, &issuer, supply, full, FlatRight::Split);
        let merge = grant_flat(&flat, &issuer, supply, full, FlatRight::Merge);
        let control = grant_flat(&flat, &issuer, supply, full, FlatRight::Maintain);
        let successor = grant_flat(&flat, &issuer, supply, full, FlatRight::Maintain);
        let original = place_private(&flat, start, Some(private), hold);
        let source = quiesce(&flat, original, control, successor);
        let oversized = Box::leak(Box::new(FlatConversion::<33>::new()));
        let unused = cell_slot();
        assert_eq!(
            flat.split_many(source, &[first; 32], [unused; 33], split, oversized, Fast),
            Err(hold::Error::Capacity),
        );
        assert_eq!(oversized.observe(), Ok(None));
        let receipt = Box::leak(Box::new(FlatConversion::<3>::new()));
        let outputs = [cell_slot(), cell_slot(), cell_slot()];
        assert_eq!(
            flat.split_many(source, &[third, first], outputs, split, receipt, Fast),
            Err(hold::Error::Scope),
        );
        assert_eq!(receipt.observe(), Ok(None));
        assert_eq!(flat.inspect(start).unwrap().unwrap().held, original);
        assert_eq!(allowance.balance(), Ok(occupied));

        let result = flat
            .split_many(source, &[first, third], outputs, split, receipt, Fast)
            .unwrap();
        let ConversionReceipt::Split { outputs, .. } = result else {
            panic!("three exact output holdings");
        };
        assert_converted(source);
        assert_eq!(
            outputs.map(|part| part.physical.length().get()),
            [PAGE, 2 * PAGE, PAGE],
        );
        assert_eq!(outputs.map(|part| part.held.start), [start, first, third]);
        assert_eq!(allowance.balance(), Ok(occupied));
        let sources = outputs.map(|part| quiesce(&flat, part.held, control, successor));
        let merge_receipt = Box::leak(Box::new(FlatConversion::<3>::new()));
        assert!(
            flat.merge_many(
                [sources[1], sources[0], sources[2]],
                original_slot,
                merge,
                merge_receipt,
                Fast
            )
            .is_err()
        );
        assert_eq!(merge_receipt.observe(), Ok(None));
        let result = flat
            .merge_many(sources, original_slot, merge, merge_receipt, Fast)
            .unwrap();
        let ConversionReceipt::Merge { output, .. } = result else {
            panic!("one exact merged holding");
        };
        for source in sources {
            assert_converted(source);
        }
        assert_eq!(output.range, full);
        assert_eq!(output.physical, physical);
        assert_ne!(output.cell, original_cell);
        assert_ne!(output.held, original);
        assert_eq!(allowance.balance(), Ok(occupied));
        let new_allocation = allocation_at(allocator, allocation_id, physical).unwrap();
        assert_ne!(new_allocation.0, allocation_id);

        flat.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(hold::RetirementProgress::LocalReturn(output.cell))
        );
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        let mut retired = None;
        unsafe { delete.receiver().retire(output.cell, &mut retired, Fast) }.unwrap();
        let refund = begin_return(retired.unwrap());
        assert_eq!(refund.id(), new_allocation.1);
        assert_eq!(refund.finish(Fast).unwrap().allocation, new_allocation.0);
        refund.acknowledge().unwrap();
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        assert_eq!(allowance.balance(), Ok(before));
        assert_eq!(merge_receipt.observe(), Ok(Some(result)));
        merge_receipt.acknowledge(result).unwrap();
        for authority in [hold, split, merge, control, successor] {
            authority.release().unwrap();
            flat_funding
                .root(&flat_object, authority.pend_id())
                .reclaim(Fast)
                .unwrap();
        }
        assert_eq!(flat_funding.records.capacity().unwrap(), original_capacity);
        flat_funding.finish();
        close_flat(flat_home, flat_position, flat_object);
    })
    .join()
    .unwrap();
}

#[test]
fn conversion_cannot_cancel_an_original_shared_return() {
    std::thread::spawn(|| {
        local::supply::<19>();
        let (allocator, allowance) = source(&mut None, 8 * PAGE);
        let before = allowance.balance().unwrap();
        let (allocation, spending, revoke) =
            allocate(allocator, &allowance, ByteLength::new(2 * PAGE));
        let id = allocation.id();
        let physical = allocation.physical();
        let original_key = allocation_at(allocator, id, physical).unwrap();
        let mapped = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
        let mapping = unsafe { MappedRange::new(physical, &mut mapped.0) }.unwrap();
        let material = unsafe { MappedStorage::prepare(allocation, mapping) }
            .ok()
            .unwrap();
        let private = cell_slot()
            .create_private(spending, material, Fast)
            .ok()
            .unwrap();
        let cell = private.id();
        revoke.revoke().unwrap();
        spending.release().unwrap();
        let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let position = Box::leak(Box::new(ObjectSlot::<CellObject>::new()));
        let returning = Box::leak(Box::new(CellReturn::new()));
        let object = private
            .publish_in(home.directory(), position, returning, Fast)
            .ok()
            .unwrap();
        let occupied = allowance.balance().unwrap();
        let (flat, issuer, delete, flat_home, flat_position, flat_object) = publish::<2>(2);
        let flat_funding = crate::utils::allocator::fund_pend_pool::<FlatPermit>();
        let supply = flat_funding.supply;
        let original_capacity = flat_funding.records.capacity().unwrap();
        let [start, cut, end] = [0, 1, 2].map(PageOffset::new);
        let full = PageRange::new(start, end).unwrap();
        let hold = grant_flat(&flat, &issuer, supply, full, FlatRight::Hold);
        let split = grant_flat(&flat, &issuer, supply, full, FlatRight::Split);
        let control = grant_flat(&flat, &issuer, supply, full, FlatRight::Maintain);
        let successor = grant_flat(&flat, &issuer, supply, full, FlatRight::Maintain);
        let release = grant_flat(&flat, &issuer, supply, full, FlatRight::Release);
        let ticket = slot_request()
            .prepare(
                SlotOperation::hold_shared(
                    flat.id(),
                    start,
                    hold.reference(),
                    object.publication_id(),
                    cell,
                ),
                Fast,
            )
            .unwrap();
        let held = flat
            .hold_shared(start, &object, cell, hold, ticket, Fast)
            .unwrap();
        ticket
            .acknowledge(ticket.receipt().unwrap().unwrap())
            .unwrap();
        let original = flat.inspect(start).unwrap().unwrap();
        let boundary = quiesce(&flat, held, control, successor);
        let receipt = Box::leak(Box::new(FlatConversion::new()));
        let outputs = [cell_slot(), cell_slot()];
        let reject = || {
            assert_eq!(
                flat.split(boundary, cut, outputs, split, receipt, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(receipt.observe(), Ok(None));
            assert_eq!(flat.inspect(start), Ok(Some(original)));
            assert_eq!(returning.reservation(), Ok(Some(cell)));
            assert_eq!(allocation_at(allocator, id, physical), Some(original_key));
            assert_eq!(allowance.balance(), Ok(occupied));
        };
        reject();
        object.revoke(Fast).unwrap();
        assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
        let returned = position.returned().unwrap().unwrap();
        let custody = returned.take().unwrap();
        returned.retire(Fast).unwrap();
        home.begin_close().unwrap();
        assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
        reject();

        let wrong = Box::leak(Box::new(CellReturn::new()));
        assert!(
            boundary
                .request
                .release(
                    &flat,
                    held,
                    boundary.round,
                    boundary.after,
                    control,
                    release,
                    wrong,
                    Fast
                )
                .is_err()
        );
        assert_eq!(wrong.observe(), Ok(None));
        assert_eq!(flat.inspect(start), Ok(Some(original)));
        boundary
            .request
            .release(
                &flat,
                held,
                boundary.round,
                boundary.after,
                control,
                release,
                custody.placed_return().unwrap(),
                Fast,
            )
            .unwrap();
        refund(returning, original, original_key);
        assert_eq!(allowance.balance(), Ok(before));
        flat.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        for authority in [hold, split, control, successor, release] {
            authority.release().unwrap();
            flat_funding
                .root(&flat_object, authority.pend_id())
                .reclaim(Fast)
                .unwrap();
        }
        assert_eq!(flat_funding.records.capacity().unwrap(), original_capacity);
        flat_funding.finish();
        close_flat(flat_home, flat_position, flat_object);
    })
    .join()
    .unwrap();
}
