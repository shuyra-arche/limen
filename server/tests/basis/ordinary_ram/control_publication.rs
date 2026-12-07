//! The actual endpoint gate participates in its one Cage publication.
use super::*;
use crate::{
    basis::{
        cage::{CageStorage, ObjectProgress},
        pend::{self, HoldingSlot, RecordCursor, RecordDiscovery},
    },
    metal::{memory::allocator::fund_pend_pool, processor::executor::local},
};
use std::boxed::Box;

#[test]
fn control_publication_is_unique_and_original_roots_retire_after_shut() {
    local::supply::<8>();
    let funding = fund_pend_pool::<Permit>();
    let control = Box::leak(Box::new(Control::new()));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let slot = Box::leak(Box::new(ObjectSlot::new()));
    let other = Box::leak(Box::new(ObjectSlot::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let publication = control
        .publish_in(home.directory(), slot, TurnMode::Slow)
        .unwrap();
    assert!(matches!(
        control.publish_in(home.directory(), other, TurnMode::Slow),
        Err(Error::Occupied)
    ));
    let (grant, _) = publication
        .issue(RootSupply::new(funding.supply, receiver), TurnMode::Slow)
        .unwrap();
    home.begin_close().unwrap();
    assert!(matches!(
        publication.issue(RootSupply::new(funding.supply, receiver), TurnMode::Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    control.shut().unwrap();
    grant.release().unwrap();
    let original = publication.publication();
    original.revoke(TurnMode::Slow).unwrap();
    assert!((0..16).any(|_| original.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached));
    let returned = slot.returned().unwrap().unwrap();
    returned.take().unwrap().shut().unwrap();
    let RecordDiscovery::Found(record) = returned
        .discover_root(funding.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original control record");
    };
    assert_eq!(record.pend_id(), grant.pend_id());
    record.reclaim(TurnMode::Slow).unwrap();
    returned.retire(TurnMode::Slow).unwrap();
    assert!(matches!(
        control.publish_in(home.directory(), other, TurnMode::Slow),
        Err(Error::Shut)
    ));
    funding.finish();
}
