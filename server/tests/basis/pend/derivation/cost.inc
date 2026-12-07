
#[test]
fn a7_actual_copy_derivation_cost() {
    use crate::cross::copy::ServiceProgress;
    use std::time::Instant;

    crate::metal::processor::executor::local::supply::<12>();
    let funding = crate::metal::memory::allocator::fund_pend_pool::<Permit>();
    let queue = resident(Queue::<2>::new());
    let (owner, parent, _) = publish(
        queue.create(Limits { message_bytes: 2, queued_bytes: 4 }).unwrap(),
        Rights::ALL,
        RootSupply::new(funding.supply, resident(HoldingSlot::new())),
    );
    let id = owner.id();
    let destination = resident(HoldingSlot::new());
    let mut elapsed = 0u128;
    const WARM: usize = 100;
    const COUNT: usize = 2000;
    for i in 0..WARM + COUNT {
        let start = Instant::now();
        let (child, revoker) = queue
            .derive_permit(parent, funding.supply, destination, Rights::PUSH, Slow)
            .unwrap();
        let ns = start.elapsed().as_nanos();
        if i >= WARM { elapsed += ns; }
        std::hint::black_box(&revoker);
        let original = child.pend_id();
        child.release().unwrap();
        assert_eq!(queue.collect_grants(id, 4), Ok(1));
        let mut cursor = RecordCursor::default();
        let mut reclaimed = false;
        for _ in 0..64 {
            match funding.supply.discover_child(&mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) if record.pend_id() == original => {
                    record.reclaim(Slow).unwrap();
                    reclaimed = true;
                    break;
                }
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        assert!(reclaimed);
    }
    std::println!("A7_DERIVE_NS={:.3}", elapsed as f64 / COUNT as f64);
    std::println!(
        "A7_LAYOUT pend={} holding={} cage={} queue={} pool={}",
        core::mem::size_of::<pend::Pend<Permit>>(),
        core::mem::size_of::<HoldingSlot<Permit>>(),
        core::mem::size_of::<CageStorage>(),
        core::mem::size_of::<Queue<2>>(),
        core::mem::size_of::<PendPool<Permit>>(),
    );
    parent.release().unwrap();
    assert_eq!(queue.collect_grants(id, 4), Ok(1));
    assert_eq!(queue.service(id, Slow), Ok(ServiceProgress::Shutting));
    assert_eq!(queue.service(id, Slow), Ok(ServiceProgress::Retired));
    reclaim(owner.publication(), funding.supply, parent.pend_id());
    funding.finish();
}
