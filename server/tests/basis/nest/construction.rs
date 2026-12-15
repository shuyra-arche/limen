//! Actual pooled management admission and independent retirement.
use super::*;
use crate::{
    basis::{
        cage::{self, CageStorage, ObjectProgress},
        nest::{
            DeckClose, DeckStorage, LinkStorage, MemoStorage, Progress, SpanStorage, ViewStorage,
        },
        pend::{self, HoldingSlot, RecordCursor, RecordDiscovery},
    },
    utils::{
        allocator::{fund_pend_pool, treaty::pool::Error as PoolError},
        sync::local,
    },
};
use limen_treaty::model::NestAddress;
use std::{boxed::Box, vec::Vec};

#[test]
fn management_shortage_preserves_publication_and_returned_origin_recovers_root() {
    local::supply::<8>();
    let funding = fund_pend_pool::<NestManagement>();
    let nest = Box::leak(Box::new(
        Nest::new(
            Box::leak(Box::new(SpanStorage::<0>::new())),
            Box::leak(Box::new(MemoStorage::<0>::new())),
            Box::leak(Box::new(ViewStorage::<0>::new())),
            Box::leak(Box::new(DeckStorage::<0>::new())),
            Box::leak(Box::new(LinkStorage::<0>::new())),
        )
        .unwrap(),
    ));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let close = Box::leak(Box::new(NestClose::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let domain = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
    let available = funding.records.capacity().unwrap().free;
    let mut occupied = Vec::new();
    for _ in 0..available {
        let mut slot = None;
        funding.records.reserve(&mut slot).unwrap();
        occupied.push(slot.unwrap());
    }
    assert!(matches!(
        nest.publish_empty(
            home.directory(),
            domain,
            RootSupply::new(funding.supply, receiver),
            close,
            TurnMode::Slow,
        ),
        Err(Error::Pend(pend::Error::Pool(PoolError::Full)))
    ));
    assert_eq!(close.original(), Ok(None));
    assert_eq!(nest.state.acquire(|state| state.generation), Ok(None));
    assert_eq!(funding.records.capacity().unwrap().free, 0);
    for slot in occupied {
        slot.cancel().ok().unwrap();
    }
    let NestPublication {
        id,
        management,
        object,
        ..
    } = nest
        .publish_empty(
            home.directory(),
            domain,
            RootSupply::new(funding.supply, receiver),
            close,
            TurnMode::Slow,
        )
        .unwrap();
    assert_eq!(nest.observe(id).unwrap().domain, Some(domain));
    assert_eq!(funding.records.capacity().unwrap().free + 1, available);
    assert_eq!(nest.advance_retirement(id), Err(Error::State));
    assert_eq!(nest.observe(id).unwrap().phase, Phase::Living);
    nest.shut_empty(management, TurnMode::Slow).unwrap();
    assert_eq!(nest.observe(id).unwrap().phase, Phase::Closing);
    object.revoke(TurnMode::Slow).unwrap();
    assert!((0..16).any(|_| object.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached));
    let returned = close.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    owner.shut(TurnMode::Slow).unwrap();
    assert_eq!(nest.advance_retirement(id), Ok(Progress::Retired));
    assert_eq!(nest.advance_retirement(id), Err(Error::Gone));
    owner.acknowledge(TurnMode::Slow).unwrap();
    assert_eq!(nest.observe(id), Err(Error::Gone));
    assert!(matches!(
        returned.retire(TurnMode::Slow),
        Err(cage::Error::Pend(pend::Error::References))
    ));
    let RecordDiscovery::Found(record) = returned
        .discover_root(funding.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original management root remains discoverable after Nest retirement");
    };
    assert_eq!(record.pend_id(), management.pend_id());
    assert_eq!(record.reclaim(TurnMode::Slow), Err(pend::Error::Installed));
    management.release().unwrap();
    record.reclaim(TurnMode::Slow).unwrap();
    returned.retire(TurnMode::Slow).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, available);
    funding.finish();
}

#[test]
fn context_issue_and_derivation_settle_the_original_typed_pool() {
    use crate::basis::nest::{DeckOperation, DeckRights};

    local::supply::<12>();
    let management = fund_pend_pool::<NestManagement>();
    let contexts = fund_pend_pool::<DeckPermit>();
    let nest = Box::leak(Box::new(
        Nest::new(
            Box::leak(Box::new(SpanStorage::<0>::new())),
            Box::leak(Box::new(MemoStorage::<0>::new())),
            Box::leak(Box::new(ViewStorage::<0>::new())),
            Box::leak(Box::new(DeckStorage::<1>::new())),
            Box::leak(Box::new(LinkStorage::<0>::new())),
        )
        .unwrap(),
    ));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let close = Box::leak(Box::new(NestClose::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let context_close = Box::leak(Box::new(DeckClose::new()));
    let context_receiver = Box::leak(Box::new(HoldingSlot::new()));
    let child_receiver = Box::leak(Box::new(HoldingSlot::new()));
    let domain = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
    let original = nest
        .publish_empty(
            home.directory(),
            domain,
            RootSupply::new(management.supply, receiver),
            close,
            TurnMode::Slow,
        )
        .unwrap();
    let available = contexts.records.capacity().unwrap().free;
    let appointment = || {
        DeckPublication::new(
            RootSupply::new(contexts.supply, context_receiver),
            context_close,
        )
    };
    let mut occupied = Vec::new();
    for _ in 0..available {
        let mut slot = None;
        contexts.records.reserve(&mut slot).unwrap();
        occupied.push(slot.unwrap());
    }
    assert!(matches!(
        nest.create_empty_deck(original.management, appointment(), TurnMode::Slow),
        Err(Error::Pend(pend::Error::Pool(PoolError::Full)))
    ));
    assert_eq!(context_close.original(), Ok(None));
    assert_eq!(contexts.records.capacity().unwrap().free, 0);
    for slot in occupied {
        slot.cancel().ok().unwrap();
    }
    let (id, grant, _) = nest
        .create_empty_deck(original.management, appointment(), TurnMode::Slow)
        .unwrap();
    let (child, _) = nest
        .derive_deck(
            original.id,
            grant,
            contexts.supply,
            child_receiver,
            DeckRights::only(DeckOperation::Inspect),
            TurnMode::Slow,
        )
        .unwrap();
    assert_eq!(contexts.records.capacity().unwrap().free + 2, available);
    assert_eq!(
        nest.inspect_deck(child, TurnMode::Slow).unwrap().phase,
        Phase::Living
    );
    assert_eq!(
        nest.close_deck_authorized(child, TurnMode::Slow),
        Err(Error::Scope)
    );
    original.object.seal(TurnMode::Slow).unwrap();
    assert_eq!(
        nest.inspect_deck(child, TurnMode::Slow).unwrap().phase,
        Phase::Living
    );
    nest.close_deck_authorized(grant, TurnMode::Slow).unwrap();
    nest.retire_empty_deck(id).unwrap();
    context_close.acknowledge(nest, id, TurnMode::Slow).unwrap();
    child.release().unwrap();
    grant.release().unwrap();
    contexts
        .child(child.pend_id())
        .reclaim(TurnMode::Slow)
        .unwrap();
    contexts
        .root(&original.object, grant.pend_id())
        .reclaim(TurnMode::Slow)
        .unwrap();
    assert_eq!(contexts.records.capacity().unwrap().free, available);
    original.management.release().unwrap();
    original.object.revoke(TurnMode::Slow).unwrap();
    assert!(
        (0..16)
            .any(|_| original.object.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached)
    );
    let returned = close.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    owner.shut(TurnMode::Slow).unwrap();
    assert_eq!(nest.advance_retirement(original.id), Ok(Progress::Retired));
    owner.acknowledge(TurnMode::Slow).unwrap();
    let RecordDiscovery::Found(record) = returned
        .discover_root(management.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original Management record");
    };
    record.reclaim(TurnMode::Slow).unwrap();
    returned.retire(TurnMode::Slow).unwrap();
    contexts.finish();
    management.finish();
}
