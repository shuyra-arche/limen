//! The original Flat slot may be reused before either old return is acknowledged.

use super::{
    Box, Fast, FundedFlat, PAGE, begin_return, cell_allowance, flat_slot, one_cell_page,
    slot_request,
};
use crate::{
    basis::{
        cell::{CellReturn, CellStorage, UseStorage},
        flat::{self, FlatRight, RetirementProgress, SlotOperation, SlotResult},
    },
    utils::sync::local,
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{PageCount, PageSize},
};

fn place_page(
    allowance: &super::Allowance,
    flat: &flat::Flat,
    at: PageOffset,
    hold: super::HoldingAccess<flat::FlatPermit>,
) -> (
    flat::HeldAt,
    super::CellId,
    crate::utils::allocator::treaty::AllocationId,
) {
    let (material, spend, close) = one_cell_page(allowance);
    let allocation = material.id();
    let storage = Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(UseStorage::<1>::new()))).unwrap(),
    ));
    let cell = storage.create_private(spend, material, Fast).ok().unwrap();
    let id = cell.id();
    close.revoke().unwrap();
    spend.release().unwrap();
    let mut source = Some(cell);
    let ticket = slot_request()
        .prepare(
            SlotOperation::HoldPrivate {
                target: flat.id(),
                at,
                hold: hold.reference(),
                cell: id,
            },
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_private(at, &mut source, id, hold, ticket, Fast)
        .unwrap();
    assert!(source.is_none());
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, SlotResult::Held(held));
    ticket.acknowledge(receipt).unwrap();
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
            SlotOperation::Release {
                source: old_held,
                release: release.reference(),
                receiver: sink,
            },
            Fast,
        )
        .unwrap();
    assert_eq!(
        next.release(old_held, sink, release, stale, Fast),
        Err(flat::Error::Scope)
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
        Err(flat::Error::Cell(crate::basis::cell::Error::Occupied))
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
            SlotOperation::Release {
                source: middle.0,
                release: release.reference(),
                receiver: sink,
            },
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
    ticket.acknowledge(receipt).unwrap();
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
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    funding.finish();
    assert_eq!(allowance.balance(), Ok(initial));
}
