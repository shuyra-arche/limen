//! Register forms of the intrinsic User(0x8004) execution relation.
//! These values name only the already trusted current Unit, never another
//! Unit or any memory. Decoding does not publish or consume a request.

use core::num::NonZeroU64;

use crate::{
    routing::{self, Form, Selector},
    start::PROFILE,
};

const REGISTER: u64 = PROFILE << 48;
pub const REQUEST: u64 = REGISTER | (1 << 40);
pub const RECALL: u64 = REGISTER | (2 << 40);
pub const FORGET: u64 = REGISTER | (3 << 40);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Yield(NonZeroU64),
    Exit(u64),
    Poll(NonZeroU64),
    Wait(NonZeroU64),
    Forget(NonZeroU64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    Unknown,
    Invalid,
    Routed,
}

/// Select only the documented intrinsic register forms. A nonzero
/// destination/receipt belongs to the separate routed receiver, and is
/// never silently converted to access to the current Unit.
pub fn decode(selector: u64, words: [u64; 6]) -> Result<Control, DecodeError> {
    let [handle, sequence, operation, first, second, third] = words;
    let prefix = Selector::decode(selector).map_err(|error| match error {
        routing::Error::Unknown => DecodeError::Unknown,
        routing::Error::Invalid => DecodeError::Invalid,
    })?;
    if handle != 0 {
        return Err(DecodeError::Routed);
    }
    if prefix.form() != Form::Register {
        return Err(DecodeError::Invalid);
    }
    let serial = || NonZeroU64::new(sequence).ok_or(DecodeError::Invalid);
    Ok(match (selector, operation, first, second, third) {
        (REQUEST, 1, 0, 0, 0) => Control::Yield(serial()?),
        (REQUEST, 2, value, 0, 0) if sequence == 0 => Control::Exit(value),
        (RECALL, 0, 0, 0, 0) => Control::Poll(serial()?),
        (RECALL, 1, 0, 0, 0) => Control::Wait(serial()?),
        (FORGET, 0, 0, 0, 0) => Control::Forget(serial()?),
        _ => return Err(DecodeError::Invalid),
    })
}
