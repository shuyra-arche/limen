//! The original Flat slot may be reused before either old return is acknowledged.

use super::{
    Box, Fast, FundedFlat, PAGE, begin_return, cell_allowance, flat_slot, one_cell_page,
    slot_request,
};
use crate::{
    basis::{
        hold::{self, FlatRight, RetirementProgress, SlotOperation, SlotResult},
        material::{CellReturn, CellStorage, grip},
    },
    utils::sync::local,
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{PageCount, PageSize},
};

pub(super) fn place_page(
    allowance: &super::Allowance,
    flat: &hold::Flat,
    at: PageOffset,
    hold: super::HoldingAccess<hold::FlatPermit>,
) -> (
    hold::HeldAt,
    super::CellId,
    crate::utils::allocator::treaty::AllocationId,
) {
    let (material, spend, close) = one_cell_page(allowance);
    let allocation = material.id();
    let storage = Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
    ));
    let cell = storage.create_private(spend, material, Fast).ok().unwrap();
    let id = cell.id();
    close.revoke().unwrap();
    spend.release().unwrap();
    let mut source = Some(cell);
    let request = slot_request();
    let input = SlotOperation::hold_private(flat.id(), at, hold.reference(), id);
    let ticket = request.prepare(input, Fast).unwrap();
    // A ticket reserves its result, never the caller's disposition.
    let other = PageOffset::new(at.get() + 1);
    assert_eq!(
        flat.hold_private(other, &mut source, id, hold, ticket, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(source.as_ref().unwrap().id(), id);
    assert_eq!(ticket.receipt(), Ok(None));
    let held = flat
        .hold_private(at, &mut source, id, hold, ticket, Fast)
        .unwrap();
    assert!(source.is_none());
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, SlotResult::Held(held));
    // The original private input is gone. Only this result can be replayed.
    assert_eq!(
        flat.hold_private(at, &mut source, id, hold, ticket, Fast),
        Ok(held)
    );
    ticket.acknowledge(receipt).unwrap();
    let next = request.prepare(input, Fast).unwrap();
    assert_eq!(
        flat.hold_private(at, &mut source, id, hold, ticket, Fast),
        Err(hold::Error::Gone)
    );
    assert_eq!(next.receipt(), Ok(None));
    next.cancel().unwrap();
    (held, id, allocation)
}

#[test]
fn same_flat_slot_rejects_old_held_at_while_original_returns_are_pending() {
    local::supply::<16>();
    let allowance = cell_allowance();
    let initial = allowance.balance().unwrap();
    let slot = flat_slot::<1>();
    let at = PageOffset::new(0);
    let range = PageRange::new(at, PageOffset::new(1)).unwrap();
    let place = || {
        let (flat, issuer, delete, funding) =
            FundedFlat::publish::<4>(slot, PageCount::new(1), PageSize::new(PAGE).unwrap());
        let (hold, _) = funding.grant(&flat, &issuer, range, FlatRight::Hold);
        let (held, id, allocation) = place_page(&allowance, &flat, at, hold);
        (flat, issuer, delete, funding, held, id, allocation)
    };
    let (original, _, old_delete, old_funding, old_held, old_cell, first_allocation) = place();
    original.begin_delete(old_delete, Fast).unwrap();
    assert_eq!(
        original.advance_retirement(old_delete, Fast),
        Ok(RetirementProgress::LocalReturn(old_cell))
    );
    assert_eq!(
        original.advance_retirement(old_delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    let old_receipt = old_delete.receipt().unwrap().unwrap();

    let (next, issuer, next_delete, next_funding, next_held, next_cell, next_allocation) = place();
    assert_ne!(original.id(), next.id());
    assert_ne!(old_cell, next_cell);
    assert_ne!(old_held, next_held);
    let (release, _) = next_funding.grant(&next, &issuer, range, FlatRight::Release);
    let sink: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let stale = slot_request()
        .prepare(
            SlotOperation::release(old_held, release.reference(), sink),
            Fast,
        )
        .unwrap();
    assert_eq!(
        next.release(old_held, sink, release, stale, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(stale.receipt(), Ok(None));
    stale.cancel().unwrap();
    assert_eq!(sink.observe(), Ok(None));
    let replacement = next.inspect(at).unwrap().unwrap();
    assert_eq!(replacement.held, next_held);
    assert_eq!(replacement.cell, next_cell);
    assert_eq!(old_delete.receiver().observe(), Ok(Some(old_cell)));
    assert_eq!(old_delete.receipt(), Ok(Some(old_receipt)));

    next.begin_delete(next_delete, Fast).unwrap();
    assert_eq!(
        next.advance_retirement(next_delete, Fast),
        Ok(RetirementProgress::LocalReturn(next_cell))
    );
    assert_eq!(
        next.advance_retirement(next_delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    for (delete, id, allocation) in [
        (old_delete, old_cell, first_allocation),
        (next_delete, next_cell, next_allocation),
    ] {
        let mut material = None;
        unsafe { delete.receiver().retire(id, &mut material, Fast) }.unwrap();
        let receipt = begin_return(material.unwrap());
        assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
        receipt.acknowledge().unwrap();
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
    }
    old_funding.finish();
    next_funding.finish();
    assert_eq!(allowance.balance(), Ok(initial));
}

#[test]
fn delete_rechecks_the_first_remaining_range_after_a_blocked_return_and_an_independent_exit() {
    local::supply::<16>();
    let allowance = cell_allowance();
    let initial = allowance.balance().unwrap();
    let (flat, issuer, delete, funding) = FundedFlat::publish::<4>(
        flat_slot::<3>(),
        PageCount::new(7),
        PageSize::new(PAGE).unwrap(),
    );
    let scope = PageRange::new(PageOffset::new(0), PageOffset::new(7)).unwrap();
    let (hold, _) = funding.grant(&flat, &issuer, scope, FlatRight::Hold);
    let (release, _) = funding.grant(&flat, &issuer, scope, FlatRight::Release);
    // Storage order and address order differ, and there is a gap on each side.
    let [high, low, middle] =
        [5, 1, 3].map(|offset| place_page(&allowance, &flat, PageOffset::new(offset), hold));
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::LocalReturn(low.1))
    );
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Err(hold::Error::Cell(crate::basis::material::Error::Occupied))
    );
    assert_eq!(delete.receiver().observe(), Ok(Some(low.1)));
    assert_eq!(
        flat.inspect(middle.0.start).unwrap().unwrap().held,
        middle.0
    );

    // Release wins for the next original. No saved position may be consumed
    // when DELETE resumes after returning the first Cell.
    let sink: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let ticket = slot_request()
        .prepare(
            SlotOperation::release(middle.0, release.reference(), sink),
            Fast,
        )
        .unwrap();
    flat.release(middle.0, sink, release, ticket, Fast).unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(
        receipt.result,
        SlotResult::Released {
            held: middle.0,
            cell: middle.1
        }
    );
    assert_eq!(flat.inspect(middle.0.start), Ok(None));
    assert_eq!(flat.inspect(high.0.start).unwrap().unwrap().held, high.0);
    assert_eq!(delete.receiver().observe(), Ok(Some(low.1)));
    assert_eq!(sink.observe(), Ok(Some(middle.1)));

    for (held, id, allocation) in [low, middle, high] {
        let mut material = None;
        if held == middle.0 {
            unsafe { sink.retire(id, &mut material, Fast) }.unwrap();
        } else {
            if held == high.0 {
                assert_eq!(
                    flat.advance_retirement(delete, Fast),
                    Ok(RetirementProgress::LocalReturn(id))
                );
            }
            unsafe { delete.receiver().retire(id, &mut material, Fast) }.unwrap();
        }
        let receipt = begin_return(material.unwrap());
        assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
        receipt.acknowledge().unwrap();
    }
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    // Even after the refund and Flat retirement, the old request reports
    // its handoff. It cannot refill the empty receiver or repeat a refund.
    assert_eq!(sink.observe(), Ok(None));
    flat.release(middle.0, sink, release, ticket, Fast).unwrap();
    assert_eq!(ticket.receipt(), Ok(Some(receipt)));
    assert_eq!(sink.observe(), Ok(None));
    ticket.acknowledge(receipt).unwrap();
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    funding.finish();
    assert_eq!(allowance.balance(), Ok(initial));
}

#[test]
fn exact_lookup_rejects_an_old_position_after_a_move_out_and_back() {
    local::supply::<16>();
    let allowance = cell_allowance();
    let initial = allowance.balance().unwrap();
    let start = PageOffset::new(1);
    let range = PageRange::new(start, PageOffset::new(2)).unwrap();
    let owner = || {
        let (flat, issuer, delete, funding) = FundedFlat::publish::<4>(
            flat_slot::<1>(),
            PageCount::new(2),
            PageSize::new(PAGE).unwrap(),
        );
        let (hold, _) = funding.grant(&flat, &issuer, range, FlatRight::Hold);
        let (send, _) = funding.grant(&flat, &issuer, range, FlatRight::Transfer);
        (flat, delete, funding, hold, send)
    };
    let (left, left_delete, left_funding, left_hold, left_send) = owner();
    let (right, right_delete, right_funding, right_hold, right_send) = owner();
    let (first, cell, allocation) = place_page(&allowance, &left, start, left_hold);
    let original = left.prepare_slot(first).unwrap();
    let transfer = |from: &hold::Flat,
                    at,
                    to: &hold::Flat,
                    send: super::HoldingAccess<hold::FlatPermit>,
                    receive: super::HoldingAccess<hold::FlatPermit>| {
        let ticket = slot_request()
            .prepare(
                SlotOperation::transfer(at, send.reference(), to.id(), start, receive.reference()),
                Fast,
            )
            .unwrap();
        let next = from
            .transfer(at, to, start, send, receive, ticket, Fast)
            .unwrap();
        let receipt = ticket.receipt().unwrap().unwrap();
        assert_eq!(receipt.result, SlotResult::Transferred(next));
        ticket.acknowledge(receipt).unwrap();
        assert_eq!(from.inspect(start), Ok(None));
        assert_eq!(to.inspect(start).unwrap().unwrap().cell, cell);
        next
    };
    let moved = transfer(&left, first, &right, left_send, right_hold);
    assert!(matches!(right.prepare_slot(first), Err(hold::Error::Scope)));
    let again = transfer(&right, moved, &left, right_send, left_hold);
    assert_ne!(first, again);
    assert_eq!(again.start, first.start);
    assert_eq!(left.inspect(start).unwrap().unwrap().held, again);

    // The same Cell is back at the same page. Even an earlier plan that
    // names both original storage positions cannot edit the new holding.
    assert_eq!(original.recheck(), Err(hold::Error::Gone));
    let mut wrong = again;
    wrong.start = PageOffset::new(0);
    for stale in [first, wrong] {
        assert!(matches!(left.prepare_slot(stale), Err(hold::Error::Gone)));
    }
    assert_eq!(left.prepare_slot(again).unwrap().recheck(), Ok(cell));

    left.begin_delete(left_delete, Fast).unwrap();
    assert_eq!(
        left.advance_retirement(left_delete, Fast),
        Ok(RetirementProgress::LocalReturn(cell))
    );
    let mut material = None;
    unsafe { left_delete.receiver().retire(cell, &mut material, Fast) }.unwrap();
    let refund = begin_return(material.unwrap());
    assert_eq!(refund.finish(Fast).unwrap().allocation, allocation);
    refund.acknowledge().unwrap();
    right.begin_delete(right_delete, Fast).unwrap();
    for (flat, delete, funding) in [
        (left, left_delete, left_funding),
        (right, right_delete, right_funding),
    ] {
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(RetirementProgress::Retired)
        );
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        funding.finish();
    }
    assert_eq!(allowance.balance(), Ok(initial));
}
