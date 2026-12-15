use super::{Arrival, Delivery};

#[test]
fn unknown_wake_preserves_the_original_late_entry() {
    let late = Arrival::new();
    late.record(Delivery::Unknown);
    assert_eq!(late.ready(true), None);
    assert_eq!(late.ready(false), Some(true));
    assert!(late.enter());
    assert!(!late.enter());
    assert_eq!(late.ready(true), None);
    late.resident();
    assert_eq!(late.ready(true), Some(true));
    assert!(!late.enter());
}

#[test]
fn refusal_cannot_satisfy_a_required_processor_or_reopen_it() {
    let refused = Arrival::new();
    refused.record(Delivery::Refused);
    assert!(!refused.enter());
    assert_eq!(refused.ready(true), Some(false));
    assert_eq!(refused.ready(false), Some(true));
    let early = Arrival::new();
    assert!(early.enter());
    early.resident();
    early.record(Delivery::Unknown);
    assert_eq!(early.ready(true), Some(true));
    let missing = Arrival::new();
    missing.record(Delivery::Accepted);
    assert_eq!(missing.ready(true), None);
}

#[test]
fn concurrent_arrivals_share_one_entry_across_an_uncertain_wake() {
    use std::{sync::Barrier, thread};

    let arrival = Arrival::new();
    let start = Barrier::new(3);
    thread::scope(|scope| {
        let enter = || {
            start.wait();
            arrival.enter()
        };
        let first = scope.spawn(enter);
        let second = scope.spawn(enter);
        start.wait();
        arrival.record(Delivery::Unknown);
        assert_ne!(first.join().unwrap(), second.join().unwrap());
    });

    // Entry alone still leaves the required peer outstanding. Optional
    // progress and a later delivery observation cannot grant another entry.
    assert_eq!(arrival.ready(true), None);
    assert_eq!(arrival.ready(false), Some(true));
    assert!(!arrival.enter());
    arrival.resident();
    assert_eq!(arrival.ready(true), Some(true));
    assert!(!arrival.enter());
}
