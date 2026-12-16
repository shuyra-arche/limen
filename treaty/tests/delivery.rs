use limen_treaty::units::{RegisterError::Invalid, delivery::*};

#[test]
fn exact_templates_and_optional_limits_consume_the_entire_input() {
    let grant = [1, 0, 10, 20, 1, 5, 1, 3, 4, 1, 4, 2, 7, 0];
    assert!(matches!(
        Call::capture(CAGE, &grant),
        Ok(Call::Reserve(_, _, Spec::Grant { modes: 5, .. }))
    ));
    for i in 0..grant.len() {
        assert_eq!(Call::capture(CAGE, &grant[..i]), Err(Invalid))
    }
    for (i, v) in [
        (1, 1),
        (2, 0),
        (5, 0),
        (5, 8),
        (6, 2),
        (10, 7),
        (11, 16),
        (12, 8),
        (13, 2),
    ] {
        let mut bad = grant;
        bad[i] = v;
        assert_eq!(Call::capture(CAGE, &bad), Err(Invalid));
    }
    for mode in 1..=3 {
        let without = Call::capture(CAGE, &[2, 0, 1, 2, 3, mode, 0]).is_ok();
        let with = Call::capture(CAGE, &[2, 0, 1, 2, 3, mode, 1, 3, 0x501, 1, 0]).is_ok();
        assert_eq!(without, mode != 2);
        assert_eq!(with, mode == 2);
    }
    assert!(Limit::decode(&[1, 2, 1, 0, 1, u64::MAX, 1]).is_err());
    assert!(Limit::decode(&[3, 0x1000, 6, 0]).is_err());
    assert!(Limit::decode(&[3, 0x1000, 10, 0]).is_err());
    assert!(Limit::decode(&[2, 3, 1, 0, 3, 4, 0, 3]).is_err());
}

#[test]
fn initial_is_bounded_by_template_count_and_exact_output_indices() {
    let mut words = vec![2, 1, 2, 0x1001, 1 << 16, 3, 3, 1, 32];
    for i in 0..32 {
        words.extend([2, i, 3, 0x1000, 4, 0]);
    }
    let Spec::Initial(group) = Spec::decode(&words).unwrap() else {
        panic!()
    };
    assert_eq!(group.templates().count(), 32);
    for (i, n) in [
        (8, 33),
        (8, 0),
        (8, 31),
        (10, 32),
        (5, 4),
        (7, 2),
        (6, 0),
        (4, 1),
    ] {
        let mut wrong = words.clone();
        wrong[i] = n;
        assert!(Spec::decode(&wrong).is_err())
    }
    words.truncate(9);
    for _ in 0..32 {
        words.extend([1, 1, 0, 2, 3, 1, 0, 0, 1, 0, 4]);
    }
    assert_eq!(words.len() + 4, MAX_INPUT_WORDS);
    assert!(Spec::decode(&words).is_ok());
    words.push(0);
    assert!(Spec::decode(&words).is_err());
}

#[test]
fn history_has_exact_domain_key_and_nested_length() {
    assert!(Call::capture(COPY, &[6, 0, 3, 4, 5, 6, 7]).is_ok());
    assert!(Call::capture(CAGE, &[6, 0, 3, 4, 5, 6, 7]).is_err());
    for (lo, hi, seq) in [(1, 2, 0), (0, 0, 3)] {
        assert!(Call::capture(CAGE, &[8, 0, 1, 2, lo, hi, seq]).is_err());
    }
    assert_eq!(
        Disposition::decode(COPY, &[3, 16, 65537, 0]),
        Ok(Disposition::Failed(65537))
    );
    assert!(Disposition::decode(CAGE, &[3, 16, 65537, 0]).is_err());
    assert_eq!(Receipt::decode(&[3, 0]), Ok(Receipt::Cancelled));
    assert!(Receipt::decode(&[2, 1, 42]).is_err());
    for kind in [3, 4] {
        assert!(Spec::decode(&[kind, 0, 0, 1]).is_err());
        assert!(Spec::decode(&[kind, 0, 1, 0]).is_err());
        assert!(Spec::decode(&[kind, 0, 1, 9]).is_ok());
    }
}

#[test]
fn receipt_checks_original_shape_and_padding_before_consumption() {
    let bytes = Spec::Bytes([1, 2], 3);
    let payload = Spec::Payload([1, 2], 3);
    let mut packet = [2, 48, 1, 2, 3, 4, 3, 0x636261];
    assert!(Receipt::for_spec(&packet, bytes).is_ok());
    assert!(Receipt::for_spec(&packet, payload).is_err());
    packet[7] |= 1 << 24;
    assert!(Receipt::for_spec(&packet, bytes).is_err());
    assert!(Receipt::for_spec(&[2, 56, 1, 2, 3, 4, 3, 5, 6], payload).is_ok());
    assert!(Receipt::for_spec(&[2, 56, 1, 2, 3, 4, 3, 5, 5], payload).is_err());
    let group = Spec::decode(&[
        2,
        1,
        2,
        CAGE,
        1 << 16,
        OPEN,
        3,
        0,
        2,
        2,
        0,
        3,
        0x1000,
        4,
        0,
        2,
        1,
        3,
        0x1000,
        11,
        0,
    ])
    .unwrap();
    assert!(Receipt::for_spec(&[2, 24, 2, 7, 8], group).is_ok());
    assert!(Receipt::for_spec(&[2, 24, 2, 7, 7], group).is_err());
    assert!(Receipt::for_spec(&[2, 16, 1, 7], group).is_err());
    assert!(Receipt::for_spec(&[2, 24, 2, 7, 0], group).is_err());
}
