use super::*;
use std::boxed::Box;

use crate::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published},
        cell::direct::ByteRequest,
        pend::{HoldingAccess, HoldingSlot, PendPool, PooledRecord, RootSupply},
    },
    utils::allocator::{
        cell_allowance, fund_pend_pool, one_cell_page,
        treaty::{AllocationId, Allowance},
    },
};

static FIRST: UseReceiver = UseReceiver::new();
static SECOND: UseReceiver = UseReceiver::new();

// These record-level tests exercise a detached index, not a native effect.
// Their physical source is nevertheless an actually published Cell and its
// original Pend, never a synthetic authority manufactured for the index.
struct Fixture {
    home: CageOwner,
    position: &'static ObjectSlot<CellObject>,
    returning: &'static CellReturn,
    object: Published<CellObject>,
    id: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
    consumer: &'static ByteRequest,
}

impl Fixture {
    fn publish(slot: &'static CellStorage, allowance: &Allowance) -> Self {
        let (material, spending, closing) = one_cell_page(allowance);
        let allocation = material.id();
        let physical = material.physical();
        let private = slot
            .create_private(spending, material, TurnMode::Fast)
            .ok()
            .unwrap();
        let id = private.id();
        closing.revoke().unwrap();
        spending.release().unwrap();
        let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let position = Box::leak(Box::new(ObjectSlot::new()));
        let returning = Box::leak(Box::new(CellReturn::new()));
        let object = private
            .publish_in(home.directory(), position, returning, TurnMode::Fast)
            .ok()
            .unwrap();
        Self {
            home,
            position,
            returning,
            object,
            id,
            allocation,
            physical,
            consumer: Box::leak(Box::new(ByteRequest::new())),
        }
    }

    fn grant(
        &self,
        supply: &'static PendPool<CellPermit>,
    ) -> (PooledRecord<CellPermit>, HoldingAccess<CellPermit>) {
        let position = Box::leak(Box::new(HoldingSlot::new()));
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let (holding, _) = self
            .object
            .issue_access(
                RootSupply::new(supply, position),
                range,
                UseRequest::for_direct_bytes(self.consumer, Rights::READ_WRITE),
                TurnMode::Fast,
            )
            .unwrap();
        let mut cursor = pend::RecordCursor::default();
        loop {
            match self.object.discover_root(supply, &mut cursor, 2).unwrap() {
                pend::RecordDiscovery::Found(record) if record.pend_id() == holding.pend_id() => {
                    return (record, holding);
                }
                pend::RecordDiscovery::Found(_) | pend::RecordDiscovery::More => {}
                pend::RecordDiscovery::End => panic!("original Cell root"),
            }
        }
    }

    fn finish(self, grants: &[(PooledRecord<CellPermit>, HoldingAccess<CellPermit>)]) {
        for (record, grant) in grants {
            grant.release().unwrap();
            record.reclaim(TurnMode::Fast).unwrap();
        }
        self.object.revoke(TurnMode::Fast).unwrap();
        assert!(
            (0..16)
                .any(|_| self.object.advance(TurnMode::Fast).unwrap() == ObjectProgress::Detached)
        );
        let returned = self.position.returned().unwrap().unwrap();
        let object = returned.take().unwrap();
        assert_eq!(object.id(), self.id);
        object.release(TurnMode::Fast).ok().unwrap();
        returned.retire(TurnMode::Fast).unwrap();
        self.home.begin_close().unwrap();
        assert!(
            (0..16)
                .any(|_| self.home.advance_close(TurnMode::Fast).unwrap() == CloseProgress::Retired)
        );
        let mut retired = None;
        unsafe { self.returning.retire(self.id, &mut retired, TurnMode::Fast) }.unwrap();
        let mut receipt = None;
        unsafe { retired.unwrap().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        let refunded = receipt.finish(TurnMode::Fast).unwrap();
        assert_eq!(refunded.allocation, self.allocation);
        assert_eq!(refunded.physical, self.physical);
        receipt.acknowledge().unwrap();
    }
}

fn ordinary_slot() -> &'static CellStorage {
    Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(UseStorage::<2>::new()))).unwrap(),
    ))
}

fn consumer() -> UseConsumer {
    UseConsumer(pend::UseTarget::new::<CellId>(
        1,
        Generation::FIRST,
        Slot::new(0).unwrap(),
        Generation::FIRST,
    ))
}

fn instance(generation: Generation) -> CellId {
    CellId {
        slot: 1,
        generation,
    }
}

fn access_id(cell: CellId) -> UseId {
    UseId(Key::new(cell, Slot::new(0).unwrap(), Generation::FIRST))
}

#[test]
fn prepared_access_is_not_an_accepted_access() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<8>();
        let allowance = cell_allowance();
        let before = allowance.balance().unwrap();
        let fixture = Fixture::publish(ordinary_slot(), &allowance);
        let funding = fund_pend_pool();
        let a = fixture.grant(funding.supply);
        let b = fixture.grant(funding.supply);
        let source = a.1;
        let other_source = b.1;
        let cell = fixture.id;
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let prepared = UseState::Issued {
            receiver: &FIRST,
            source,
        };
        let consumer = consumer();
        let rights = Rights::READ_WRITE;
        let (mut record, access) = UseRecord::prepare(access_id(cell), range, rights, prepared);
        let wrong = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2048)).unwrap();

        assert_eq!(record.check_consumer(&access, consumer), Err(Error::Access));
        assert_eq!(
            record.adopt_general(&access, &FIRST, source, wrong, rights, consumer),
            Err(Error::Scope)
        );
        assert_eq!(
            record.adopt_general(&access, &FIRST, source, range, Rights::READ, consumer),
            Err(Error::Scope)
        );
        assert_eq!(
            record.adopt_general(&access, &SECOND, source, range, rights, consumer),
            Err(Error::Scope)
        );
        assert_eq!(record.check_consumer(&access, consumer), Err(Error::Access));
        assert_eq!(
            record.adopt_general(&access, &FIRST, other_source, range, rights, consumer),
            Err(Error::Scope)
        );
        assert_eq!(
            record.adopt_general(&access, &FIRST, source, range, rights, consumer),
            Ok(())
        );
        assert_eq!(record.check_consumer(&access, consumer), Ok(()));
        let other = UseConsumer(pend::UseTarget::new::<CellId>(
            2,
            Generation::FIRST,
            Slot::new(0).unwrap(),
            Generation::FIRST,
        ));
        assert_eq!(record.check_consumer(&access, other), Err(Error::Scope));
        assert_eq!(record.check_consumer(&access, consumer), Ok(()));
        assert_eq!(
            record.adopt_general(&access, &FIRST, source, range, rights, consumer),
            Err(Error::Access)
        );
        fixture.finish(&[a, b]);
        funding.finish();
        assert_eq!(allowance.balance(), Ok(before));
    })
    .join()
    .unwrap();
}

#[test]
fn reusing_the_cell_position_does_not_reuse_the_access_identity() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<8>();
        let allowance = cell_allowance();
        let before = allowance.balance().unwrap();
        let slot = ordinary_slot();
        let fixture = Fixture::publish(slot, &allowance);
        let funding = fund_pend_pool();
        let old_grant = fixture.grant(funding.supply);
        let first = fixture.id;
        let physical = fixture.physical;
        let allocation = fixture.allocation;
        let source = old_grant.1;
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let prepared = UseState::Issued {
            receiver: &FIRST,
            source,
        };
        let consumer = consumer();
        let rights = Rights::READ_WRITE;
        let (mut old, original) = UseRecord::prepare(access_id(first), range, rights, prepared);
        old.adopt_general(&original, &FIRST, source, range, rights, consumer)
            .unwrap();

        fixture.finish(&[old_grant]);
        let fixture = Fixture::publish(slot, &allowance);
        let new_grant = fixture.grant(funding.supply);
        let next = fixture.id;
        assert_ne!(first, next);
        assert_ne!(allocation, fixture.allocation);
        assert_eq!(physical, fixture.physical);
        let source = new_grant.1;
        let prepared = UseState::Issued {
            receiver: &FIRST,
            source,
        };
        let (mut record, current) = UseRecord::prepare(access_id(next), range, rights, prepared);
        assert_ne!(current.id, original.id);
        assert_eq!(
            record.adopt_general(&original, &FIRST, source, range, rights, consumer),
            Err(Error::Scope)
        );
        assert_eq!(
            record.check_consumer(&current, consumer),
            Err(Error::Access)
        );
        record
            .adopt_general(&current, &FIRST, source, range, rights, consumer)
            .unwrap();
        assert_eq!(
            record.check_consumer(&original, consumer),
            Err(Error::Scope)
        );
        assert_eq!(record.check_consumer(&current, consumer), Ok(()));
        fixture.finish(&[new_grant]);
        funding.finish();
        assert_eq!(allowance.balance(), Ok(before));
    })
    .join()
    .unwrap();
}

#[test]
fn exclusive_acceptance_owns_the_gate_until_the_original_access_settles() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<8>();
        let mut store = GeneralUses::new(Box::leak(Box::new(UseStorage::<2>::new()))).unwrap();
        let allowance = cell_allowance();
        let before = allowance.balance().unwrap();
        let fixture = Fixture::publish(ordinary_slot(), &allowance);
        let funding = fund_pend_pool();
        let grant = fixture.grant(funding.supply);
        let source = grant.1;
        let cell = fixture.id;
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let rights = Rights::READ;
        let first = store.prepare(cell, range, rights, &FIRST, source).unwrap();
        assert_eq!(store.direct_position(cell), Err(Error::Occupied));
        let second = store.prepare(cell, range, rights, &SECOND, source).unwrap();
        assert_eq!(
            store.accept(&first, &FIRST, source, range, rights, consumer(), true),
            Err(Error::Occupied)
        );
        store.cancel(&second, &SECOND).unwrap();
        assert_eq!(
            store.accept(&first, &SECOND, source, range, rights, consumer(), true),
            Err(Error::Scope)
        );
        let next = store.prepare(cell, range, rights, &SECOND, source).unwrap();
        store.cancel(&next, &SECOND).unwrap();
        store
            .accept(&first, &FIRST, source, range, rights, consumer(), true)
            .unwrap();
        assert_eq!(store.cancel(&first, &FIRST), Err(Error::Scope));
        assert_eq!(store.cancel(&second, &SECOND), Err(Error::Scope));
        assert!(matches!(
            store.prepare(cell, range, rights, &SECOND, source),
            Err(Error::Occupied)
        ));
        assert_eq!(store.direct_position(cell), Err(Error::Occupied));
        store.settle(first.id);
        assert!(store.is_empty());
        let next = store.prepare(cell, range, rights, &SECOND, source).unwrap();
        assert_ne!(first.id, next.id);
        assert!(matches!(store.cancel(&first, &FIRST), Err(Error::Scope)));
        store
            .accept(&next, &SECOND, source, range, rights, consumer(), false)
            .unwrap();
        let another = store.prepare(cell, range, rights, &FIRST, source).unwrap();
        store.cancel(&another, &FIRST).unwrap();
        store.settle(next.id);
        assert!(store.is_empty());

        let direct = store.direct_position(cell).unwrap();
        assert_ne!(direct, next.id);
        let adopted = store.publish_direct(direct, range, rights, consumer());
        assert_eq!(store.cancel(&adopted, &FIRST), Err(Error::Scope));
        assert_eq!(store.direct_position(cell), Err(Error::Occupied));
        store.settle(direct);
        assert!(store.is_empty());
        fixture.finish(&[grant]);
        funding.finish();
        assert_eq!(allowance.balance(), Ok(before));
    })
    .join()
    .unwrap();
}

#[test]
fn wrong_slot_kind_rejects_publication_without_consuming_identity() {
    let ordinary = Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(UseStorage::<1>::new()))).unwrap(),
    ));
    let table = Box::leak(Box::new(CellStorage::for_table()));
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    ordinary.plan(&mut plan);
    table.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert!(matches!(ordinary.preflight_table(held), Err(Error::Scope)));
        assert!(matches!(table.preflight_general(held), Err(Error::Scope)));
        let ordinary_id = ordinary.preflight_general(held).unwrap().id;
        let table_id = table.preflight_table(held).unwrap();
        assert_ne!(ordinary_id, table_id);
        assert_eq!(ordinary_id.generation, Generation::FIRST);
        assert_eq!(table_id.generation, Generation::FIRST);
        assert_eq!(ordinary.preflight_general(held).unwrap().id, ordinary_id);
        assert_eq!(table.preflight_table(held).unwrap(), table_id);
    })
    .unwrap();
}

#[test]
fn prepaid_return_is_not_an_empty_or_received_position() {
    let returning = CellReturn::new();
    let id = instance(Generation::FIRST);
    let other = instance(Generation::next(Some(id.generation)).unwrap());
    let mut workspace = TurnWorkspace::<1>::new();
    let mut plan = workspace.plan();
    returning.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert_eq!(returning.check_empty(held), Ok(()));
        assert_eq!(returning.reserve(held, id), Ok(()));
        assert_eq!(returning.observe_locked(held), None);
        assert_eq!(returning.check_empty(held), Err(Error::Occupied));
        assert_eq!(returning.reserve(held, other), Err(Error::Occupied));
        assert_eq!(returning.check_reserved(held, id), Ok(()));
        assert_eq!(returning.cancel_reserved(held, other), Err(Error::Scope));
    })
    .unwrap();
    assert_eq!(returning.observe(), Ok(None));
    assert_eq!(returning.reservation(), Ok(Some(id)));
    let mut plan = workspace.plan();
    returning.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert_eq!(returning.cancel_reserved(held, id), Ok(()));
        assert_eq!(returning.check_empty(held), Ok(()));
        assert_eq!(returning.reserve(held, other), Ok(()));
        assert_eq!(returning.check_reserved(held, id), Err(Error::Scope));
        assert_eq!(returning.cancel_reserved(held, other), Ok(()));
    })
    .unwrap();
    assert_eq!(returning.reservation(), Ok(None));
}

#[test]
fn original_disposition_return_cannot_be_replaced_by_a_vacant_receiver() {
    let original: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let other: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let id = instance(Generation::FIRST);
    let stale = instance(Generation::next(Some(id.generation)).unwrap());
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    original.plan(&mut plan);
    other.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        original.reserve(held, id).unwrap();
        assert_eq!(original.check_disposition(held, id, Some(original)), Ok(()));
        assert_eq!(
            other.check_disposition(held, id, Some(original)),
            Err(Error::Scope)
        );
        assert_eq!(
            original.check_disposition(held, stale, Some(original)),
            Err(Error::Scope)
        );
        assert_eq!(
            original.check_disposition(held, id, None),
            Err(Error::Occupied)
        );
        assert_eq!(other.check_disposition(held, id, None), Ok(()));
        assert_eq!(original.cancel_reserved(held, id), Ok(()));
    })
    .unwrap();
}

#[test]
fn pooled_cell_derivation_rechecks_the_original_range_audience_and_ancestry() {
    crate::utils::sync::local::supply::<9>();
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let fixture = Fixture::publish(ordinary_slot(), &allowance);
    let funding = fund_pend_pool::<CellPermit>();
    let root = Box::leak(Box::new(HoldingSlot::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let next = Box::leak(Box::new(HoldingSlot::new()));
    let full = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let half = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2048)).unwrap();
    let read = UseRequest::for_direct_bytes(fixture.consumer, Rights::READ);
    let write = UseRequest::for_direct_bytes(fixture.consumer, Rights::WRITE);
    let foreign =
        UseRequest::for_direct_bytes(Box::leak(Box::new(ByteRequest::new())), Rights::READ);
    let capacity = funding.records.capacity().unwrap().free;
    assert!(capacity >= 3);
    let (parent, revoke) = fixture
        .object
        .issue_access(
            RootSupply::new(funding.supply, root),
            full,
            read,
            TurnMode::Fast,
        )
        .unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 1);

    // Both rejected constraints preserve the actual pool and receiver.
    assert!(matches!(
        derive_access(
            parent,
            funding.supply,
            receiver,
            half,
            write,
            TurnMode::Fast
        ),
        Err(Error::Scope)
    ));
    assert!(matches!(
        derive_access(
            parent,
            funding.supply,
            receiver,
            half,
            foreign,
            TurnMode::Fast
        ),
        Err(Error::Scope)
    ));
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 1);
    let (child, _) =
        derive_access(parent, funding.supply, receiver, half, read, TurnMode::Fast).unwrap();
    assert!(matches!(
        derive_access(child, funding.supply, next, full, read, TurnMode::Fast),
        Err(Error::Scope)
    ));
    let (grandchild, _) =
        derive_access(child, funding.supply, next, half, read, TurnMode::Fast).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity - 3);

    // Prepare through the complete pooled ancestry, not just derive it.
    let preparation = Box::leak(Box::new(UseReceiver::new()));
    assert_eq!(
        preparation.prepare(grandchild, full, read, TurnMode::Fast),
        Err(Error::Scope)
    );
    assert_eq!(preparation.observe(), Ok(None));
    let access = preparation
        .prepare(grandchild, half, read, TurnMode::Fast)
        .unwrap();
    assert_eq!(preparation.observe(), Ok(Some(access)));
    preparation.cancel(access, TurnMode::Fast).unwrap();
    assert_eq!(preparation.observe(), Ok(None));

    // Recover the root from its Origin and children from their actual supply.
    let root_record = funding.root(&fixture.object, parent.pend_id());
    parent.release().unwrap();
    assert_eq!(
        root_record.reclaim(TurnMode::Fast),
        Err(pend::Error::References)
    );
    revoke.revoke().unwrap();
    grandchild.release().unwrap();
    funding
        .child(grandchild.pend_id())
        .reclaim(TurnMode::Fast)
        .unwrap();
    child.release().unwrap();
    funding
        .child(child.pend_id())
        .reclaim(TurnMode::Fast)
        .unwrap();
    root_record.reclaim(TurnMode::Fast).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, capacity);
    fixture.finish(&[]);
    funding.finish();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn reused_preparation_rechecks_the_original_use_and_its_own_holding() {
    crate::utils::sync::local::supply::<12>();
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let fixture = Fixture::publish(ordinary_slot(), &allowance);
    let funding = fund_pend_pool();
    let first = fixture.grant(funding.supply);
    let second = fixture.grant(funding.supply);
    let receiver = Box::leak(Box::new(UseReceiver::new()));
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let request = UseRequest::for_direct_bytes(fixture.consumer, Rights::READ);
    let check = |candidate: &UseCandidate| {
        let mut workspace = TurnWorkspace::<{ 2 + pend::HOLDING_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        candidate.plan_access(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            candidate.check_prepared(held, candidate.audience)
        })
        .unwrap()
    };
    let old = receiver
        .prepare(first.1, range, request, TurnMode::Fast)
        .unwrap();
    let stale = receiver.discover_access(old).unwrap();
    receiver.cancel(old, TurnMode::Fast).unwrap();

    // Reuse the same receiver, Cell position, range and audience. The old
    // source remains live but can no longer authorize this preparation.
    let current = receiver
        .prepare(second.1, range, request, TurnMode::Fast)
        .unwrap();
    assert_ne!(current, old);
    assert_eq!(current.0.slot(), old.0.slot());
    assert_eq!(check(&stale), Err(Error::Scope));
    let candidate = receiver.discover_access(current).unwrap();
    assert_eq!(check(&candidate), Ok(candidate.audience));

    second.1.release().unwrap();
    assert_eq!(check(&candidate), Err(Error::Pend(pend::Error::Exhausted)));
    second.0.reclaim(TurnMode::Fast).unwrap();
    assert_eq!(receiver.cancel(old, TurnMode::Fast), Err(Error::Scope));
    assert_eq!(receiver.observe(), Ok(Some(current)));
    receiver.cancel(current, TurnMode::Fast).unwrap();
    fixture.finish(&[first]);
    funding.finish();
    assert_eq!(allowance.balance(), Ok(before));
}
