use limen_treaty::reply::{Guarantee, Phase, Tag, Transport};

#[test]
fn transfer_failure_preserves_phase_and_guarantee() {
    let tag = Tag::decode(10 | (4 << 16) | (3 << 24)).unwrap();
    assert_eq!(
        tag,
        Tag {
            transport: Transport::Address,
            phase: Phase::Done,
            guarantee: Guarantee::Lost
        }
    );
    for word in [17, 8 << 16, 4 << 24, 1 << 32, 1 << 63] {
        assert!(Tag::decode(word).is_err());
    }
}
