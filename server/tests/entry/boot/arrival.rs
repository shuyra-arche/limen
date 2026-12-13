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
