use super::*;

#[test]
fn refusals_preserve_resource_and_publication_evidence() {
    for refusal in [
        Refusal::from(History::ObserverCapacity),
        Refusal::from(TurnAcquireError::Capacity),
        Refusal::from(SourceError::Cage(cage::Error::Capacity)),
        Refusal::from(request::Error::Pend(pend::Error::Capacity)),
        Refusal::from(request::Error::Cage(cage::Error::Pend(
            pend::Error::Acquire(TurnAcquireError::Capacity),
        ))),
    ] {
        assert_eq!(refusal.words(), [Transport::Capacity as u64, 0, 0]);
    }
    assert_eq!(
        Refusal::from(History::DecisionPending).words(),
        [Transport::Busy as u64, 0, 0]
    );
    assert_eq!(
        Refusal::from(History::SlotOccupied).unpublished().words(),
        [Tag::new(Transport::Busy, Phase::Unpublished).encode(), 0, 0]
    );
    assert_eq!(
        Refusal::from(request::Error::Pend(pend::Error::Revoked)),
        Refusal::Denied
    );
    assert_eq!(
        Refusal::from(SourceError::Pend(pend::Error::Exhausted)),
        Refusal::Stale
    );
    assert_eq!(
        Refusal::from(request::Error::Unsupported),
        Refusal::Unsupported
    );
}
