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

#[test]
fn resolve_and_share_do_not_need_the_edge_supply_turn() {
    local::supply::<8>();
    let funding = fund_pend_pool::<u8>();
    let source = Box::leak(Box::new(HoldingSlot::new()));
    let target = Box::leak(Box::new(HoldingSlot::<u8>::new()));
    let (original, _) = funding.supply.test_issue(source, 7).unwrap();
    let mut work = TurnWorkspace::<2>::new();
    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan_authority(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(TurnMode::Slow, |held| original.resolve(held))
            .unwrap(),
        Ok(7)
    );

    // The private root has only its Node and holding position. Share adds
    // just the receiver; no Edge Pool Turn or edge allocation is admitted.
    let mut work = TurnWorkspace::<3>::new();
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan_authority(&mut plan).unwrap();
    target.plan(&mut plan);
    let shared = plan
        .acquire(TurnMode::Slow, |held| {
            let receiver = target.prepare(held)?;
            original.deliver_to(held, receiver, DeliveryMode::Share)
        })
        .unwrap()
        .unwrap();
    assert_eq!(original.pend_id(), shared.pend_id());
    original.release().unwrap();
    shared.release().unwrap();
    funding
        .supply
        .test_record(original.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    funding.finish();
}
