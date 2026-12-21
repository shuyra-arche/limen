use super::*;
use metal::model::ByteOffset;
use std::boxed::Box;

use crate::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published},
        material::direct::ByteRequest,
        pend::{HoldingAccess, HoldingSlot, PendPool, PooledRecord, RootSupply},
    },
    utils::allocator::{
        cell_allowance, fund_pend_pool, one_cell_page,
        treaty::{AllocationId, Allowance},
    },
};

static FIRST: grip::Palm = grip::Palm::new();
static SECOND: grip::Palm = grip::Palm::new();

// These record-level tests exercise a detached index, not a native effect.
// Their physical source is nevertheless an actually published Cell and its
// original Pend, never a synthetic authority manufactured for the index.
struct Fixture {
    home: CageOwner,
    position: &'static ObjectSlot<CellObject>,
    returning: &'static CellReturn,
    object: Published<CellObject>,
    id: CellId,
    locator: CellLocator,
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
        let locator = private.reference();
        assert_eq!(locator.id(), id);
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
            locator,
            allocation,
            physical,
            consumer: Box::leak(Box::new(ByteRequest::new())),
        }
    }

    fn grant(
        &self,
        supply: &'static PendPool<CellPermit>,
    ) -> (PooledRecord<CellPermit>, HoldingAccess<CellPermit>) {
        let (r, h, _) = self.revocable_grant(supply);
        (r, h)
    }

    fn revocable_grant(
        &self,
        supply: &'static PendPool<CellPermit>,
    ) -> (
        PooledRecord<CellPermit>,
        HoldingAccess<CellPermit>,
        pend::BranchRevoker,
    ) {
        let position = Box::leak(Box::new(HoldingSlot::new()));
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let (holding, revoker) = self
            .object
            .issue_access(
                RootSupply::new(supply, position),
                range,
                grip::Spec::for_direct_bytes(self.consumer, Rights::READ_WRITE),
                TurnMode::Fast,
            )
            .unwrap();
        let mut cursor = pend::RecordCursor::default();
        loop {
            match self.object.discover_root(supply, &mut cursor, 2).unwrap() {
                pend::RecordDiscovery::Found(record) if record.pend_id() == holding.pend_id() => {
                    return (record, holding, revoker);
                }
                pend::RecordDiscovery::Found(_) | pend::RecordDiscovery::More => {}
                pend::RecordDiscovery::End => panic!("original Cell root"),
            }
        }
    }

    fn finish(self, grants: &[(PooledRecord<CellPermit>, HoldingAccess<CellPermit>)]) {
        self.close(grants);
        self.refund();
    }

    fn close(&self, grants: &[(PooledRecord<CellPermit>, HoldingAccess<CellPermit>)]) {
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
    }

    fn refund(self) {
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
        CellStorage::for_general(Box::leak(Box::new(grip::Pool::<2>::new()))).unwrap(),
    ))
}

fn consumer() -> grip::Consumer {
    grip::Consumer::new::<CellId>(
        1,
        Generation::FIRST,
        Slot::new(0).unwrap(),
        Generation::FIRST,
    )
}

fn instance(generation: Generation) -> CellId {
    CellId {
        slot: 1,
        generation,
    }
}

#[test]
fn retained_use_positions_require_the_same_original_cell_generation() {
    let original = instance(Generation::FIRST);
    let next = instance(Generation::next(Some(Generation::FIRST)).unwrap());
    let other = CellId {
        slot: 2,
        ..original
    };
    let position = Key::new((), Slot::new(1).unwrap(), Generation::FIRST);
    let grant = original.access(position);
    assert_eq!(original.position(grant), Some(position));
    for foreign in [other, next] {
        let same_number = foreign.access(position);
        assert_ne!(grant, same_number);
        assert_eq!(original.position(same_number), None);
        assert_eq!(foreign.position(grant), None);
        assert_eq!(foreign.position(same_number), Some(position));
    }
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
        let mut store = grip::Book::new(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap();
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let consumer = consumer();
        let rights = Rights::READ_WRITE;
        let key = store.prepare(range, rights, &FIRST, source).unwrap();
        let wrong = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2048)).unwrap();

        assert_eq!(store.accepted(key, consumer).err(), Some(Error::Access));
        for (receiver, grant, bytes, ceiling) in [
            (&FIRST, source, wrong, rights),
            (&FIRST, source, range, Rights::READ),
            (&SECOND, source, range, rights),
            (&FIRST, other_source, range, rights),
        ] {
            assert_eq!(
                store.accept(key, receiver, grant, bytes, ceiling, consumer, false),
                Err(Error::Scope)
            );
            assert_eq!(store.accepted(key, consumer).err(), Some(Error::Access));
        }
        store
            .accept(key, &FIRST, source, range, rights, consumer, false)
            .unwrap();
        let other = grip::Consumer::new::<CellId>(
            2,
            Generation::FIRST,
            Slot::new(0).unwrap(),
            Generation::FIRST,
        );
        assert_eq!(store.accepted(key, other).err(), Some(Error::Scope));
        assert!(store.accepted(key, consumer).is_ok());
        assert_eq!(
            store.accept(key, &FIRST, source, range, rights, consumer, false),
            Err(Error::Access)
        );
        store.settle(key);
        assert_eq!(store.accepted(key, consumer).err(), Some(Error::Scope));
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
        let stale_locator = fixture.locator;
        let physical = fixture.physical;
        let allocation = fixture.allocation;
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let receiver = Box::leak(Box::new(grip::Palm::new()));
        let original = receiver
            .prepare(
                old_grant.1,
                range,
                grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ),
                TurnMode::Fast,
            )
            .unwrap();
        assert_eq!(original.cell(), first);
        receiver.cancel(original, TurnMode::Fast).unwrap();
        fixture.finish(&[old_grant]);

        let fixture = Fixture::publish(slot, &allowance);
        let new_grant = fixture.grant(funding.supply);
        let next = fixture.id;
        assert_ne!(first, next);
        let mut workspace = TurnWorkspace::<1>::new();
        let mut recheck = workspace.plan();
        slot.plan(&mut recheck);
        recheck
            .acquire(TurnMode::Fast, |held| {
                assert_eq!(stale_locator.id(), first);
                assert_eq!(stale_locator.check_open(held), Err(Error::Scope));
                assert_eq!(fixture.locator.check_open(held), Ok(()));
            })
            .unwrap();
        assert_ne!(allocation, fixture.allocation);
        assert_eq!(physical, fixture.physical);
        let current = receiver
            .prepare(
                new_grant.1,
                range,
                grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ),
                TurnMode::Fast,
            )
            .unwrap();
        assert_eq!(current.cell(), next);
        assert_eq!(current.0.slot(), original.0.slot());
        assert_ne!(current.0.generation(), original.0.generation());

        // A private native preparation is reachable for cleanup after
        // an interrupted step. Identical physical addresses cannot stand
        // in for the original Cell and access generations.
        {
            use crate::{basis::mapping, custody::effect::EffectStorage};
            let mut owner = Box::leak(Box::new(EffectStorage::<u64, 1>::new())).bind();
            let local = {
                let effects = &mut owner;
                let local = effects.vacant().unwrap();
                effects.free_effect().unwrap().stage(current, 5);
                let interrupted = effects.cancel(|native| {
                    *native = 7;
                    Err(mapping::Error::Busy)
                });
                assert_eq!(interrupted, Err(mapping::Error::Busy));
                local
            };
            let effects = &mut owner;
            assert!(effects.has_preparation());
            assert_eq!(effects.vacant(), Err(mapping::Error::Capacity));
            assert!(matches!(
                effects.staged(original),
                Err(mapping::Error::Scope)
            ));
            assert_eq!(*effects.staged(current).unwrap().native(), 7);
            effects
                .cancel(|native| {
                    assert_eq!(*native, 7);
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                effects.cancel(|_| panic!("already cancelled")),
                Err(mapping::Error::State)
            );
            assert_eq!(effects.vacant(), Ok(local));
            assert!(matches!(
                effects.staged(current),
                Err(mapping::Error::Scope)
            ));
        }
        // Hold either the local key or the enclosing instance fixed. Neither
        // an obsolete generation nor another Cell may resolve or cancel it.
        let foreign = CellId {
            slot: ptr::from_ref(ordinary_slot()).addr(),
            ..next
        };
        for stale in [
            original,
            grip::Id(Key::new(first, current.0.slot(), current.0.generation())),
            grip::Id(Key::new(foreign, current.0.slot(), current.0.generation())),
            grip::Id(Key::new(next, current.0.slot(), original.0.generation())),
        ] {
            assert!(matches!(receiver.discover_access(stale), Err(Error::Scope)));
            assert_eq!(receiver.cancel(stale, TurnMode::Fast), Err(Error::Scope));
            assert_eq!(receiver.observe(), Ok(Some(current)));
        }
        let candidate = receiver.discover_access(current).unwrap();
        let mut workspace = TurnWorkspace::<{ 2 + pend::HOLDING_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        candidate.plan_access(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            let owner = current.consumer::<ByteRequest>();
            let (accepted, _) = candidate
                .accept(held, owner, candidate.audience, &[])
                .unwrap();
            assert_eq!(accepted.id(), current);
            let mut cell = slot.locked(held);
            let other_range = ByteRange::new(ByteOffset::new(8), ByteOffset::new(4096)).unwrap();
            assert_eq!(
                accepted.original_extent(
                    &mut cell,
                    original.consumer::<ByteRequest>(),
                    range,
                    Rights::READ
                ),
                Err(Error::Scope)
            );
            assert_eq!(
                accepted.original_extent(&mut cell, owner, other_range, Rights::READ),
                Err(Error::Scope)
            );
            assert_eq!(
                accepted.original_extent(&mut cell, owner, range, Rights::READ_WRITE),
                Err(Error::Access)
            );
            assert_eq!(
                accepted.original_extent(&mut cell, owner, range, Rights::READ),
                Ok(physical)
            );
            assert_eq!(
                accepted.check_finish(
                    &mut cell,
                    original.consumer::<ByteRequest>(),
                    physical,
                    Rights::READ
                ),
                Err(Error::Scope)
            );
            accepted
                .check_finish(&mut cell, owner, physical, Rights::READ)
                .unwrap();
            let key = accepted.registration();
            assert_eq!(key.target(held), Ok(Some(owner)));
            accepted.finish(held);
            assert_eq!(key.target(held), Ok(None));
            let cell = slot.locked(held);
            assert!(cell.state.general().unwrap().grips.is_empty());
        })
        .unwrap();
        assert_eq!(receiver.observe(), Ok(None));
        fixture.finish(&[new_grant]);
        funding.finish();
        assert_eq!(allowance.balance(), Ok(before));
    })
    .join()
    .unwrap();
}

// This exercises the effect positions, not an actual hardware mapping.
// Keep two real access generations alive while the two native obligations
// make independent progress in the same prepaid storage.
#[test]
fn failed_cancellation_and_withdrawal_keep_distinct_effect_slots() {
    use crate::{
        basis::mapping::{self, DeckId, NestId, ViewId, view::EffectPosition},
        custody::effect::EffectStorage,
        utils::identity::treaty::Key,
    };
    crate::utils::sync::local::supply::<8>();
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let funding = fund_pend_pool();
    let a = Fixture::publish(ordinary_slot(), &allowance);
    let b = Fixture::publish(ordinary_slot(), &allowance);
    let left = a.grant(funding.supply);
    let right = b.grant(funding.supply);
    let prepare = |fixture: &Fixture, grant| {
        let receiver = Box::leak(Box::new(grip::Palm::new()));
        let use_id = receiver
            .prepare(
                grant,
                ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap(),
                grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ),
                TurnMode::Fast,
            )
            .unwrap();
        (&*receiver, use_id)
    };
    let (first, earlier) = prepare(&a, left.1);
    let (second, current) = prepare(&b, right.1);
    let key = Key::new((), Slot::new(0).unwrap(), Generation::FIRST);
    let view = ViewId::at(DeckId::test_at(NestId::unused(), key), (key, key));
    for private_first in [false, true] {
        let mut effects = Box::leak(Box::new(EffectStorage::<u64, 2>::new())).bind();
        let local = effects.vacant().unwrap();
        effects.free_effect().unwrap().stage(earlier, 10);
        // Refusal after inspecting the native work must preserve the
        // original request, including when another Grip is presented.
        let staged = effects.staged(earlier).unwrap();
        assert_eq!(*staged.native(), 10);
        let original = core::ptr::from_ref(staged.native());
        assert!(matches!(
            effects.staged(current),
            Err(mapping::Error::Scope)
        ));
        assert!(effects.has_preparation());
        assert!(matches!(effects.free_effect(), Err(mapping::Error::Busy)));
        let ticket: EffectPosition = (view, effects.staged(earlier).unwrap().accept(view));
        assert_eq!(ticket.1, local);
        assert!(matches!(
            effects.staged(earlier),
            Err(mapping::Error::Scope)
        ));
        assert_eq!(effects.retained(ticket), Ok(&10));
        assert!(core::ptr::eq(original, effects.retained(ticket).unwrap()));
        assert!(!effects.has_preparation());
        let pending = effects.vacant().unwrap();
        assert_ne!(pending, local);
        effects.free_effect().unwrap().stage(current, 20);
        assert_eq!(
            effects.cancel(|native| {
                *native += 1;
                Err(mapping::Error::Busy)
            }),
            Err(mapping::Error::Busy)
        );
        effects.begin_edit(ticket).unwrap();
        effects.require_removal(ticket);
        *effects.editing_mut(ticket) += 2;
        assert_eq!(effects.vacant(), Err(mapping::Error::Capacity));
        assert!(matches!(effects.free_effect(), Err(mapping::Error::Busy)));
        assert!(matches!(
            effects.staged(earlier),
            Err(mapping::Error::Scope)
        ));
        assert_eq!(*effects.staged(current).unwrap().native(), 21);
        assert_eq!(effects.retained(ticket), Ok(&12));
        let finish = |native: &mut u64| {
            assert_eq!(*native, 21);
            Ok(())
        };
        if private_first {
            effects.cancel(finish).unwrap();
            assert_eq!(effects.vacant(), Ok(pending));
            assert!(matches!(effects.free_effect(), Err(mapping::Error::Busy)));
            assert!(effects.removing(view));
            assert_eq!(effects.retained(ticket), Ok(&12));
            effects.settle(ticket);
        } else {
            effects.settle(ticket);
            assert_eq!(effects.vacant(), Ok(local));
            assert!(matches!(effects.free_effect(), Err(mapping::Error::Busy)));
            assert_eq!(*effects.staged(current).unwrap().native(), 21);
            effects.cancel(finish).unwrap();
        }
        assert!(effects.free_effect().is_ok());
        assert_eq!(effects.vacant(), Ok(local));
        assert!(!effects.has_preparation());
        assert_eq!(effects.editing(), None);
        assert!(matches!(
            effects.staged(current),
            Err(mapping::Error::Scope)
        ));
        assert_eq!(effects.retained(ticket), Err(mapping::Error::State));
    }
    first.cancel(earlier, TurnMode::Fast).unwrap();
    second.cancel(current, TurnMode::Fast).unwrap();
    a.finish(&[left]);
    b.finish(&[right]);
    funding.finish();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn exclusive_acceptance_owns_the_gate_until_the_original_access_settles() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<8>();
        let mut store = grip::Book::new(Box::leak(Box::new(grip::Pool::<2>::new()))).unwrap();
        let allowance = cell_allowance();
        let before = allowance.balance().unwrap();
        let fixture = Fixture::publish(ordinary_slot(), &allowance);
        let funding = fund_pend_pool();
        let grant = fixture.grant(funding.supply);
        let source = grant.1;
        let cell = fixture.id;
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let rights = Rights::READ;
        let first = store.prepare(range, rights, &FIRST, source).unwrap();
        assert_eq!(store.direct_position(cell), Err(Error::Occupied));
        let second = store.prepare(range, rights, &SECOND, source).unwrap();
        assert_eq!(
            store.accept(first, &FIRST, source, range, rights, consumer(), true),
            Err(Error::Occupied)
        );
        store.cancel(second, &SECOND).unwrap();
        assert_eq!(
            store.accept(first, &SECOND, source, range, rights, consumer(), true),
            Err(Error::Scope)
        );
        let next = store.prepare(range, rights, &SECOND, source).unwrap();
        store.cancel(next, &SECOND).unwrap();
        store
            .accept(first, &FIRST, source, range, rights, consumer(), true)
            .unwrap();
        assert_eq!(store.cancel(first, &FIRST), Err(Error::Scope));
        assert_eq!(store.cancel(second, &SECOND), Err(Error::Scope));
        assert!(matches!(
            store.prepare(range, rights, &SECOND, source),
            Err(Error::Occupied)
        ));
        assert_eq!(store.direct_position(cell), Err(Error::Occupied));
        store.settle(first);
        assert!(store.is_empty());
        let next = store.prepare(range, rights, &SECOND, source).unwrap();
        assert_ne!(first, next);
        assert!(matches!(store.cancel(first, &FIRST), Err(Error::Scope)));
        store
            .accept(next, &SECOND, source, range, rights, consumer(), false)
            .unwrap();
        let another = store.prepare(range, rights, &FIRST, source).unwrap();
        store.cancel(another, &FIRST).unwrap();
        store.settle(next);
        assert!(store.is_empty());

        let direct = store.direct_position(cell).unwrap();
        assert_ne!(direct, grip::Id(next.in_scope(cell)));
        let adopted = store.publish_direct(direct, range, rights, consumer());

        assert_eq!(store.cancel(adopted, &FIRST), Err(Error::Scope));
        assert_eq!(store.direct_position(cell), Err(Error::Occupied));
        store.settle(adopted);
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
        CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
    ));
    let table = Box::leak(Box::new(CellStorage::for_table()));
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    ordinary.plan(&mut plan);
    table.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert!(matches!(ordinary.preflight_table(held), Err(Error::Scope)));
        assert!(matches!(table.preflight_general(held), Err(Error::Scope)));
        let ordinary_id = ordinary.preflight_general(held).unwrap().id();
        let table_id = table.preflight_table(held).unwrap();
        assert_ne!(ordinary_id, table_id);
        assert!(ordinary_id.names_storage(ordinary));
        assert!(table_id.names_storage(table));
        assert!(!ordinary_id.names_storage(table));
        assert!(!table_id.names_storage(ordinary));
        assert_eq!(ordinary_id.generation, Generation::FIRST);
        assert_eq!(table_id.generation, Generation::FIRST);
        assert_eq!(ordinary.preflight_general(held).unwrap().id(), ordinary_id);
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
    let read = grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ);
    let write = grip::Spec::for_direct_bytes(fixture.consumer, Rights::WRITE);
    let foreign =
        grip::Spec::for_direct_bytes(Box::leak(Box::new(ByteRequest::new())), Rights::READ);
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
    let preparation = Box::leak(Box::new(grip::Palm::new()));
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
    let receiver = Box::leak(Box::new(grip::Palm::new()));
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let request = grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ);
    let check = |candidate: &grip::Hint| {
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

    // Even with the very same holding, only the new generation can act.
    let again = receiver
        .prepare(first.1, range, request, TurnMode::Fast)
        .unwrap();
    assert_ne!(again, old);
    assert_eq!(again.0.slot(), old.0.slot());
    assert_eq!(check(&stale), Err(Error::Scope));
    assert_eq!(receiver.cancel(old, TurnMode::Fast), Err(Error::Scope));
    assert_eq!(receiver.observe(), Ok(Some(again)));
    receiver.cancel(again, TurnMode::Fast).unwrap();

    // Reuse the same receiver, Cell position, range and audience. The old
    // source remains live but can no longer authorize this preparation.
    let current = receiver
        .prepare(second.1, range, request, TurnMode::Fast)
        .unwrap();
    assert_ne!(current, old);
    assert_eq!(current.0.slot(), old.0.slot());
    assert_eq!(check(&stale), Err(Error::Scope));
    let candidate = receiver.discover_access(current).unwrap();
    assert_eq!(
        check(&candidate).unwrap().members(),
        [candidate.audience; 2]
    );
    assert_eq!(receiver.observe(), Ok(Some(current)));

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

#[test]
fn final_cell_issue_can_return_but_cannot_reopen_the_same_storage() {
    crate::utils::sync::local::supply::<8>();
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let slot = ordinary_slot();
    let prior = core::num::NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap();
    slot.0
        .acquire(|position| {
            assert!(!position.is_live());
            assert_eq!(position.generation, None);
            position.generation = Some(Generation::try_from(prior).unwrap());
        })
        .unwrap();
    let fixture = Fixture::publish(slot, &allowance);
    let last = fixture.locator;
    assert_eq!(last.id().generation, Generation::LAST);
    assert!(last.id().names_storage(slot));
    fixture.finish(&[]);
    let mut workspace = TurnWorkspace::<1>::new();
    let mut plan = workspace.plan();
    slot.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert!(matches!(
            slot.preflight_general(held),
            Err(Error::Exhausted)
        ));
        assert_eq!(slot.check_retired(held, last.id()), Ok(()));
        assert!(last.check_open(held).is_err());
    })
    .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn a_closed_cell_keeps_its_disposition_until_the_last_palm_leaves() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<8>();
        let allowance = cell_allowance();
        let before = allowance.balance().unwrap();
        let fixture = Fixture::publish(ordinary_slot(), &allowance);
        let funding = fund_pend_pool();
        let grant = fixture.grant(funding.supply);
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let [first, second] = [(); 2].map(|_| {
            let palm = &*Box::leak(Box::new(grip::Palm::new()));
            let id = palm
                .prepare(
                    grant.1,
                    range,
                    grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ),
                    TurnMode::Fast,
                )
                .unwrap();
            (palm, id)
        });
        fixture.close(&[grant]);
        let mut scan = fixture.returning.closed_accesses(fixture.id).unwrap();
        for (palm, id) in [first, second] {
            let mut returned = None;
            assert_eq!(
                unsafe {
                    fixture
                        .returning
                        .retire(fixture.id, &mut returned, TurnMode::Fast)
                },
                Err(Error::Access)
            );
            assert!(returned.is_none());
            assert_eq!(fixture.returning.observe(), Ok(Some(fixture.id)));
            assert!(matches!(scan.advance(TurnMode::Fast), Ok(grip::Step::More)));
            assert_eq!(palm.observe(), Ok(None));
            assert!(matches!(palm.discover_access(id), Err(Error::Scope)));
        }
        assert!(matches!(scan.advance(TurnMode::Fast), Ok(grip::Step::End)));
        fixture.refund();
        funding.finish();
        assert_eq!(allowance.balance(), Ok(before));
    })
    .join()
    .unwrap();
}
#[test]
fn two_physical_uses_survive_handoff_until_each_access_returns() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<16>();
        let allowance = cell_allowance();
        let before = allowance.balance().unwrap();
        let slot = ordinary_slot();
        let fixture = Fixture::publish(slot, &allowance);
        let funding = fund_pend_pool();
        let (root, source, revoker) = fixture.revocable_grant(funding.supply);
        let initial = funding.edges.capacity().unwrap().free;
        let owner = consumer();
        let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
        let [read, write] = [Rights::READ, Rights::READ_WRITE].map(|rights| {
            let palm = Box::leak(Box::new(grip::Palm::new()));
            let id = palm
                .prepare(
                    source,
                    range,
                    grip::Spec::for_direct_bytes(fixture.consumer, rights),
                    TurnMode::Fast,
                )
                .unwrap();
            palm.discover_access(id).unwrap()
        });
        // Prepared grips consume no Pend use capacity.
        assert_eq!(funding.edges.capacity().unwrap().free, initial);
        let mut work = TurnWorkspace::<16>::new();
        let mut pins = [const { None }; 2 * pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        read.plan_access(&mut plan).unwrap();
        write.plan_access(&mut plan).unwrap();
        let (a, b) = plan
            .acquire(TurnMode::Slow, |held| {
                let (a, _) = read.accept(held, owner, read.audience, &[]).unwrap();
                let (b, _) = write.accept(held, owner, write.audience, &[]).unwrap();
                (a, b)
            })
            .unwrap();
        let first = a.registration();
        let second = b.registration();
        assert!(first != second);
        assert_eq!(funding.edges.capacity().unwrap().free, initial - 2);
        let sweep = revoker.revoke().unwrap();
        source.release().unwrap();
        for key in [first, second] {
            let pend::Discovery::Use(seen) = sweep.discover(TurnMode::Slow).unwrap() else {
                panic!("missing use")
            };
            assert!(key == seen);
            let mut plan = work.plan_with_pins(&mut pins);
            key.plan_branch(&mut plan).unwrap();
            slot.plan(&mut plan);
            plan.acquire(TurnMode::Slow, |held| {
                assert_eq!(seen.handoff_target(held), Ok(Some(owner)));
                seen.acknowledge_handoff(held);
                assert!(key.check_retirement(held).is_err());
                assert_eq!(key.target(held), Ok(Some(owner)));
                let mut cell = slot.locked(held);
                assert_eq!(
                    a.check_replacement(&mut cell, owner, &a, fixture.physical),
                    Err(Error::Scope)
                );
                a.check_replacement(&mut cell, owner, &b, fixture.physical)
                    .unwrap();
            })
            .unwrap();
        }
        assert!(matches!(
            sweep.discover(TurnMode::Slow),
            Ok(pend::Discovery::Scanned)
        ));
        assert_eq!(root.reclaim(TurnMode::Fast), Err(pend::Error::References));
        let old = a.id();
        let mut plan = work.plan_with_pins(&mut pins);
        slot.plan(&mut plan);
        first.plan_retirement(&mut plan).unwrap();
        second.plan_retirement(&mut plan).unwrap();
        plan.acquire(TurnMode::Slow, |held| {
            let mut cell = slot.locked(held);
            a.check_replacement(&mut cell, owner, &b, fixture.physical)
                .unwrap();
            a.finish(held);
            assert_eq!(first.target(held), Ok(None));
            assert_eq!(second.target(held), Ok(Some(owner)));
            let mut cell = slot.locked(held);
            assert!(
                cell.state
                    .general()
                    .unwrap()
                    .grips
                    .accepted(old.0.local(), owner)
                    .is_err()
            );
            b.check_finish(&mut cell, owner, fixture.physical, Rights::READ_WRITE)
                .unwrap();
            b.finish(held);
            assert_eq!(second.target(held), Ok(None));
            assert!(slot.locked(held).state.general().unwrap().grips.is_empty());
        })
        .unwrap();
        assert!(matches!(
            sweep.discover(TurnMode::Slow),
            Ok(pend::Discovery::Settled)
        ));
        assert_eq!(funding.edges.capacity().unwrap().free, initial);
        root.reclaim(TurnMode::Slow).unwrap();
        fixture.finish(&[]);
        funding.finish();
        assert_eq!(allowance.balance(), Ok(before));
    })
    .join()
    .unwrap();
}

#[test]
fn accepted_slice_survives_revocation_without_authorizing_another_consumer() {
    crate::utils::sync::local::supply::<16>();
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let slot = ordinary_slot();
    let fixture = Fixture::publish(slot, &allowance);
    let funding = fund_pend_pool();
    let (root, source, revoker) = fixture.revocable_grant(funding.supply);
    let range = ByteRange::new(ByteOffset::new(4095), ByteOffset::new(4096)).unwrap();
    let palm = Box::leak(Box::new(grip::Palm::new()));
    let id = palm
        .prepare(
            source,
            range,
            grip::Spec::for_direct_bytes(fixture.consumer, Rights::READ_WRITE),
            TurnMode::Fast,
        )
        .unwrap();
    let owner = id.consumer::<ByteRequest>();
    let hint = palm.discover_access(id).unwrap();
    let last = hint.physical();
    assert_eq!(last.end(), fixture.physical.end());
    assert_eq!(last.length().get(), 1);
    let mut space = TurnWorkspace::<16>::new();
    let mut pins = [const { None }; pend::HOLDING_PINS];
    let mut plan = space.plan_with_pins(&mut pins);
    hint.plan_access(&mut plan).unwrap();
    let (access, _) = plan
        .acquire(TurnMode::Slow, |held| {
            hint.accept(held, owner, hint.audience, &[])
        })
        .unwrap()
        .unwrap();
    assert_eq!(palm.observe(), Ok(None));
    let original = access.registration();
    let sweep = revoker.revoke().unwrap();
    source.release().unwrap();
    assert_eq!(root.reclaim(TurnMode::Fast), Err(pend::Error::References));
    let mut plan = space.plan_with_pins(&mut pins);
    original.plan_retirement(&mut plan).unwrap();
    slot.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        assert_eq!(original.retirement_target(held), Ok(Some(owner)));
        let mut cell = slot.locked(held);
        // A sole shared registration still cannot act as an exclusive user.
        assert_eq!(access.exclusive::<ByteRequest>(&cell), Err(Error::Access));
        assert_eq!(
            access.check_finish(&mut cell, id.consumer::<grip::Palm>(), last, Rights::READ),
            Err(Error::Scope)
        );
        assert_eq!(
            access.check_finish(&mut cell, owner, fixture.physical, Rights::READ),
            Err(Error::Scope)
        );
        assert_eq!(
            access.original_extent(&mut cell, owner, range, Rights::READ_WRITE),
            Ok(last)
        );
        access.narrow(&mut cell, owner, last).unwrap();
        assert_eq!(
            access.original_extent(&mut cell, owner, range, Rights::READ_WRITE),
            Err(Error::Access)
        );
        assert_eq!(
            access.original_extent(&mut cell, owner, range, Rights::READ),
            Ok(last)
        );
        access.finish(held);
        assert_eq!(original.target(held), Ok(None));
    })
    .unwrap();
    assert!(matches!(
        sweep.discover(TurnMode::Slow),
        Ok(pend::Discovery::Settled)
    ));
    root.reclaim(TurnMode::Slow).unwrap();
    fixture.finish(&[]);
    funding.finish();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn exclusive_access_keeps_both_original_edges_until_the_consumer_returns() {
    use TurnMode::Slow;
    crate::utils::sync::local::supply::<16>();
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let slot = ordinary_slot();
    let fixture = Fixture::publish(slot, &allowance);
    let funding = fund_pend_pool();
    let physical = fixture.grant(funding.supply);
    let controls = fund_pend_pool();
    let endpoint = Box::leak(Box::new(ObjectSlot::new()));
    let worker = fixture.consumer;
    // This test owns the permanent worker and closes its only publication.
    let published = unsafe { worker.publish_in(fixture.home.directory(), endpoint, Slow) }.unwrap();
    let (control, _) = published
        .issue(
            RootSupply::new(controls.supply, Box::leak(Box::new(HoldingSlot::new()))),
            Slow,
        )
        .unwrap();
    let range = ByteRange::new(ByteOffset::new(11), ByteOffset::new(12)).unwrap();
    let palm = Box::leak(Box::new(grip::Palm::new()));
    let id = palm
        .prepare(
            physical.1,
            range,
            grip::Spec::for_direct_bytes(worker, Rights::READ_WRITE),
            Slow,
        )
        .unwrap();
    let hint = palm.discover_access(id).unwrap();
    let owner = id.consumer::<ByteRequest>();
    let mut workspace = TurnWorkspace::<16>::new();
    let mut pins = [const { None }; 2 * pend::HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    hint.plan_access(&mut plan).unwrap();
    control.plan(&mut plan).unwrap();
    let (access, grant) = plan
        .acquire(Slow, |held| {
            let other = control
                .prepare_use(held, id.consumer::<grip::Palm>())
                .unwrap();
            assert!(matches!(
                hint.accept_direct(held, worker, other),
                Err(Error::Scope)
            ));
            let exact = control.prepare_use(held, owner).unwrap();
            hint.accept_direct(held, worker, exact).unwrap()
        })
        .unwrap();
    assert_eq!(palm.observe(), Ok(None));
    worker.shut().unwrap();
    control.release().unwrap();
    let root = controls.root(published.publication(), control.pend_id());
    assert_eq!(root.reclaim(Slow), Err(pend::Error::References));
    let mut plan = workspace.plan_with_pins(&mut pins);
    slot.plan(&mut plan);
    let edges = [grant.locator(), access.registration()];
    for edge in edges {
        edge.plan_retirement(&mut plan).unwrap();
    }
    plan.acquire(Slow, |held| {
        for edge in edges {
            assert_eq!(edge.retirement_target(held), Ok(Some(owner)));
        }
        let mut cell = slot.locked(held);
        assert_eq!(access.exclusive::<grip::Palm>(&cell), Err(Error::Scope));
        assert_eq!(
            access.narrow(&mut cell, owner, hint.physical()),
            Err(Error::Access)
        );
        assert_eq!(
            access.exclusive::<ByteRequest>(&cell),
            Ok((range, hint.physical(), Rights::READ_WRITE))
        );
        // This test has issued no native operation.
        access.finish(held);
        grant.release(held);
        for edge in edges {
            assert_eq!(edge.target(held), Ok(None));
        }
    })
    .unwrap();
    root.reclaim(Slow).unwrap();
    let object = published.publication();
    object.revoke(Slow).unwrap();
    assert!((0..16).any(|_| object.advance(Slow).unwrap() == ObjectProgress::Detached));
    let returned = endpoint.returned().unwrap().unwrap();
    returned.take().unwrap().shut().unwrap();
    returned.retire(Slow).unwrap();
    controls.finish();
    fixture.finish(&[physical]);
    funding.finish();
    assert_eq!(allowance.balance(), Ok(before));
}
