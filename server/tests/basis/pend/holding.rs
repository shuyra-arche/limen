use super::*;
use crate::metal::{memory::allocator::fund_pend_pool, processor::executor::local};
use std::boxed::Box;

impl<Permit: 'static> HoldingSlot<Permit> {
    pub(in crate::basis::pend) fn test_state(&self) -> &TurnLock<HoldingPosition> {
        &self.state
    }
}

#[test]
fn terminal_holding_generation_refuses_issue_without_consuming_record_capacity() {
    local::supply::<8>();
    let funding = fund_pend_pool::<u8>();
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let available = funding.records.capacity().unwrap().free;
    let (first, _) = funding.supply.test_issue(receiver, 7).unwrap();
    first.release().unwrap();
    funding
        .supply
        .test_record(first.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    receiver
        .state
        .acquire(|position| position.generation = Some(Generation::LAST))
        .unwrap();
    assert!(matches!(
        funding.supply.test_issue(receiver, 7),
        Err(Error::Exhausted)
    ));
    assert!(
        receiver
            .state
            .acquire(|position| position.is_vacant())
            .unwrap()
    );
    assert_eq!(funding.records.capacity().unwrap().free, available);
    funding.finish();
}
