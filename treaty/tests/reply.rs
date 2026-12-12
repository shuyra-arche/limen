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

#[test]
fn all_defined_fields_round_trip_without_changing_other_fields() {
    for transfer in 0..=16 {
        for phase in 0..=7 {
            for guarantee in 0..=3 {
                let word = transfer | phase << 16 | guarantee << 24;
                let tag = Tag::decode(word).unwrap();
                assert_eq!(tag.encode(), word);
                assert_eq!(
                    tag.with_transport(Transport::Address).encode(),
                    (word & !0xffff) | 10
                );
            }
        }
    }
}
