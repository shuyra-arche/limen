//! Actual pooled management admission and independent retirement.
use super::*;
use crate::{
    basis::{
        cage::{self, CageStorage, ObjectProgress},
        pend::{self, HoldingSlot, RecordCursor, RecordDiscovery},
    },
    metal::{
        memory::allocator::{fund_pend_pool, treaty::pool::Error as PoolError},
        processor::executor::local,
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
            Box::leak(Box::new(MappingStorage::<0>::new())),
            Box::leak(Box::new(ProjectionStorage::<0>::new())),
            Box::leak(Box::new(ContextStorage::<0>::new())),
            Box::leak(Box::new(AssociationStorage::<0>::new())),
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
    nest.shut_empty(management, TurnMode::Slow).unwrap();
    object.revoke(TurnMode::Slow).unwrap();
    assert!((0..16).any(|_| object.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached));
    let returned = close.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    owner.shut(TurnMode::Slow).unwrap();
    assert_eq!(nest.advance_retirement(id), Ok(Progress::Retired));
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
