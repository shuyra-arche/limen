use core::num::NonZeroU64;
use limen_treaty::control::{Control, DecodeError, FORGET, RECALL, REQUEST, decode};

#[test]
fn canonical_intrinsic_register_transport() {
    assert_eq!(REQUEST, 0x8004_0100_0000_0000);
    assert_eq!(RECALL, 0x8004_0200_0000_0000);
    assert_eq!(FORGET, 0x8004_0300_0000_0000);
    let sequence = NonZeroU64::new(1).unwrap();
    assert_eq!(
        decode(REQUEST, [0, 1, 1, 0, 0, 0]),
        Ok(Control::Yield(sequence))
    );
    assert_eq!(
        decode(REQUEST, [0, 0, 2, u64::MAX, 0, 0]),
        Ok(Control::Exit(u64::MAX))
    );
    assert_eq!(
        decode(RECALL, [0, 1, 0, 0, 0, 0]),
        Ok(Control::Poll(sequence))
    );
    assert_eq!(
        decode(RECALL, [0, 1, 1, 0, 0, 0]),
        Ok(Control::Wait(sequence))
    );
    assert_eq!(
        decode(FORGET, [0, 1, 0, 0, 0, 0]),
        Ok(Control::Forget(sequence))
    );
}

#[test]
fn wrong_profiles_and_nonregister_intrinsics_reject_without_interpreting_words() {
    let words = [0, 0, 2, 123, 0, 0];
    assert_eq!(decode(14, words), Err(DecodeError::Unknown));
    assert_eq!(
        decode(0x8004_0400_0000_0000, words),
        Err(DecodeError::Unknown)
    );
    assert_eq!(decode(REQUEST | 1, words), Err(DecodeError::Invalid));
    assert_eq!(
        decode(REQUEST | (1 << 32), words),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(REQUEST, [123, 0, 2, 123, 0, 0]),
        Err(DecodeError::Routed)
    );
    assert_eq!(
        decode(RECALL, [123, 1, 0, 0, 0, 0]),
        Err(DecodeError::Routed)
    );
}

#[test]
fn intrinsic_only_accepts_its_own_sequence_and_fields() {
    assert_eq!(
        decode(REQUEST, [0, 0, 1, 0, 0, 0]),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(REQUEST, [0, 1, 1, 0, 1, 0]),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(REQUEST, [0, 1, 2, 123, 0, 0]),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(REQUEST, [0, 0, 2, 123, 0, 1]),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(RECALL, [0, 0, 0, 0, 0, 0]),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(RECALL, [0, 1, 2, 0, 0, 0]),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        decode(FORGET, [0, 1, 0, 0, 1, 0]),
        Err(DecodeError::Invalid)
    );
}
