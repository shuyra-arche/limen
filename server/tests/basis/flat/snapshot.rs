use super::{
    ByteOffset, ByteRange, CellStorage, Error, FlatRetirement, FlatStorage, InitializedCell,
    PageOffset, Placement, Snapshot, pages,
};
use crate::{
    basis::{
        cell::UseStorage,
        flat::{RetirementProgress, SlotStorage},
    },
    utils::{
        allocator::{
            cell_allowance, one_cell_page,
            treaty::{AllocationId, Allowance},
        },
        sync::{
            local,
            treaty::{TurnMode::Fast, TurnWorkspace},
        },
    },
};
use std::boxed::Box;

#[test]
fn select_covers_the_half_open_byte_window_without_rounding_past_its_end() {
    let top = u64::MAX;
    for (start, end, first, limit) in [
        (0, 1, 0, 1),
        (4095, 4096, 0, 1),
        (4095, 4097, 0, 2),
        (4096, 4097, 1, 2),
        (4096, 8192, 1, 2),
        (top - 1, top, top / 4096, top / 4096 + 1),
    ] {
        let range = ByteRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap();
        let selected = pages(range);
        assert_eq!(
            (selected.start().get(), selected.end().get()),
            (first, limit)
        );
    }
}

fn placement() -> Placement {
    Placement {
        flat: Box::leak(Box::new(
            FlatStorage::new(Box::leak(Box::new(SlotStorage::<2>::new()))).unwrap(),
        )),
        cell: Box::leak(Box::new(
            CellStorage::for_general(Box::leak(Box::new(UseStorage::<1>::new()))).unwrap(),
        )),
        retirement: Box::leak(Box::new(FlatRetirement::new())),
    }
}

fn publish(owner: &Placement, allowance: &Allowance, bytes: &[u8]) -> (Snapshot, AllocationId) {
    let (material, spending, closing) = one_cell_page(allowance);
    let id = material.id();
    let mut prepared = Some(InitializedCell::copied(material, bytes).ok().unwrap());
    let mut workspace = TurnWorkspace::<8>::new();
    let mut plan = workspace.plan();
    owner.plan(&mut plan, spending).unwrap();
    let snapshot = plan
        .acquire(Fast, |turn| {
            owner.publish(turn, spending, &mut prepared, bytes.len())
        })
        .unwrap()
        .unwrap();
    assert!(prepared.is_none());
    closing.revoke().unwrap();
    spending.release().unwrap();
    let flat = owner.flat(&snapshot).unwrap();
    let at = snapshot
        .check_select(
            snapshot.select(),
            snapshot.physical().snapshot_slice().bytes,
        )
        .unwrap();
    assert_eq!(flat.inspect(PageOffset::new(0)).unwrap().unwrap().held, at);
    (snapshot, id)
}

fn read(owner: &Placement, snapshot: Snapshot, output: &mut [u8]) -> Result<(), Error> {
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    owner.plan_read(&mut plan);
    let permit = snapshot.physical();
    plan.acquire(Fast, |turn| {
        owner.read(
            turn,
            &snapshot,
            permit,
            permit.snapshot_slice().bytes,
            output,
        )
    })?
}

fn retire(owner: &Placement, (snapshot, allocation): (Snapshot, AllocationId)) {
    let flat = owner.flat(&snapshot).unwrap();
    let delete = snapshot.delete();
    let cell = snapshot.physical().snapshot_slice().cell;
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::LocalReturn(cell))
    );
    let mut material = None;
    // The fixture keeps the allocation mapped through its original return.
    unsafe { delete.receiver().retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
}

#[test]
fn snapshot_never_redirects_a_read_to_another_owner_or_a_reused_instance() {
    local::supply::<16>();
    let allowance = cell_allowance();
    let initial = allowance.balance().unwrap();
    let a = placement();
    let b = placement();
    let first = publish(&a, &allowance, b"ab");
    let other = publish(&b, &allowance, b"cd");
    let old = first.0;
    assert_eq!(old.slot, other.0.slot);
    assert_eq!(old.held().flat().partial_cmp(&other.0.held().flat()), None);
    assert_eq!(
        old.check_select(other.0.select(), old.physical().snapshot_slice().bytes),
        Err(Error::Scope)
    );
    let mut bytes = [0xff; 2];
    for wrong in [
        Placement { flat: b.flat, ..a },
        Placement { cell: b.cell, ..a },
        Placement {
            retirement: b.retirement,
            ..a
        },
    ] {
        assert_eq!(read(&wrong, old, &mut bytes), Err(Error::Gone));
        assert_eq!(bytes, [0xff; 2]);
    }
    read(&a, old, &mut bytes).unwrap();
    assert_eq!(&bytes, b"ab");
    retire(&a, first);
    let next = publish(&a, &allowance, b"ef");
    assert_eq!(old.slot, next.0.slot);
    assert!(old.held().flat() < next.0.held().flat());
    assert!(matches!(old.held().discover(), Err(Error::Gone)));
    assert_eq!(read(&a, old, &mut bytes), Err(Error::Gone));
    assert_eq!(&bytes, b"ab");
    read(&b, other.0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"cd");
    read(&a, next.0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"ef");
    retire(&a, next);
    retire(&b, other);
    assert_eq!(allowance.balance(), Ok(initial));
}
