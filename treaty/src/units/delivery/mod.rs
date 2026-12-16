//! The receipt and delivery operations of Cage and Copy 1.0.
use super::RegisterError as Error;
use crate::model::Handle;
mod spec;
pub use spec::{Initial, Limit, Scope, Spec, Target, Template};

pub const OPEN: u64 = 65280;
pub const CAGE: u64 = 0x100f;
pub const COPY: u64 = 0x1007;
pub const MAX_INPUT_WORDS: usize = 4 + 9 + 32 * 11;
pub type Identity = [u64; 2];
fn identity(value: Identity) -> Result<Identity, Error> {
    if value == [0, 0] {
        Err(Error::Invalid)
    } else {
        Ok(value)
    }
}
fn handle(word: u64) -> Result<Handle, Error> {
    Handle::from_word(word).ok_or(Error::Invalid)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestKey {
    pub route: Identity,
    pub sequence: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address {
    pub authority: Handle,
    pub key: u64,
}
impl Address {
    fn decode(authority: u64, key: u64) -> Result<Self, Error> {
        if key == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            authority: handle(authority)?,
            key,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Share,
    Derive(Limit),
    Transfer,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call<'a> {
    Open(Handle, Handle, u64, Address),
    Reserve(Handle, Handle, Spec<'a>),
    Deliver(Handle, Address, Mode),
    Cancel(Address),
    InspectReceive(Address),
    ForgetReceive(Address),
    InspectDelivery(Address, RequestKey),
    ForgetDelivery(Address, RequestKey),
    Pull(Handle, Address),
}
impl<'a> Call<'a> {
    pub fn capture(contract: u64, words: &'a [u64]) -> Result<Self, Error> {
        use Error::{Invalid, Unsupported};
        let &[op, 0, ref args @ ..] = words else {
            return Err(Invalid);
        };
        match (contract, op, args) {
            (CAGE | COPY, OPEN, [provision, target, class @ (1 | 2), h, k]) => Ok(Self::Open(
                handle(*provision)?,
                handle(*target)?,
                *class,
                Address::decode(*h, *k)?,
            )),
            (CAGE | COPY, OPEN, _) => Err(Invalid),
            (CAGE, 1, [receiver, branch, spec @ ..]) => Ok(Self::Reserve(
                handle(*receiver)?,
                handle(*branch)?,
                Spec::decode(spec)?,
            )),
            (CAGE, 2, [source, h, k, mode, present, tail @ ..]) => {
                let mode = match (*mode, *present, tail) {
                    (1, 0, []) => Mode::Share,
                    (3, 0, []) => Mode::Transfer,
                    (2, 1, limit) => Mode::Derive(Limit::decode(limit)?),
                    _ => return Err(Invalid),
                };
                Ok(Self::Deliver(
                    handle(*source)?,
                    Address::decode(*h, *k)?,
                    mode,
                ))
            }
            (CAGE, 3 | 6 | 7, [h, k]) => {
                let address = Address::decode(*h, *k)?;
                Ok(match op {
                    3 => Self::Cancel(address),
                    6 => Self::InspectReceive(address),
                    _ => Self::ForgetReceive(address),
                })
            }
            (CAGE, 8 | 9, [h, k, lo, hi, sequence]) | (COPY, 6 | 7, [h, k, lo, hi, sequence]) => {
                if *sequence == 0 {
                    return Err(Invalid);
                }
                let key = RequestKey {
                    route: identity([*lo, *hi])?,
                    sequence: *sequence,
                };
                let a = Address::decode(*h, *k)?;
                Ok(if op % 2 == 0 {
                    Self::InspectDelivery(a, key)
                } else {
                    Self::ForgetDelivery(a, key)
                })
            }
            (COPY, 5, [source, h, k]) => Ok(Self::Pull(handle(*source)?, Address::decode(*h, *k)?)),
            (CAGE, 1..=3 | 6..=9, _) | (COPY, 5..=7, _) | (_, 0, _) => Err(Invalid),
            _ => Err(Unsupported),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Pending,
    Delivered,
    Failed(u64),
}
impl Disposition {
    pub fn decode(contract: u64, words: &[u64]) -> Result<Self, Error> {
        match (contract, words) {
            (CAGE | COPY, [1, 0]) => Ok(Self::Pending),
            (CAGE | COPY, [2, 8, 1]) => Ok(Self::Delivered),
            (COPY, [3, 16, reason @ 65537..=65540, 0]) => Ok(Self::Failed(*reason)),
            _ => Err(Error::Invalid),
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Receipt<'a> {
    Reserved,
    Cancelled,
    Delivered(&'a [u64]),
}
impl<'a> Receipt<'a> {
    pub fn decode(words: &'a [u64]) -> Result<Self, Error> {
        match words {
            [1, 0] => Ok(Self::Reserved),
            [3, 0] => Ok(Self::Cancelled),
            [2, n, body @ ..] if !body.is_empty() && *n == core::mem::size_of_val(body) as u64 => {
                Ok(Self::Delivered(body))
            }
            _ => Err(Error::Invalid),
        }
    }
}

impl<'a> Receipt<'a> {
    /// Validate a Delivered body against the receiver's own original template.
    /// The wire result carries no discriminator for the four shapes.
    pub fn for_spec(words: &'a [u64], spec: Spec<'_>) -> Result<Self, Error> {
        let receipt = Self::decode(words)?;
        let Self::Delivered(body) = receipt else {
            return Ok(receipt);
        };
        match (spec, body) {
            (Spec::Grant { .. }, [word]) => {
                handle(*word)?;
            }
            (Spec::Initial(group), [count, handles @ ..])
                if group.count == *count && handles.len() as u64 == *count =>
            {
                for (i, &word) in handles.iter().enumerate() {
                    handle(word)?;
                    if handles[..i].contains(&word) {
                        return Err(Error::Invalid);
                    }
                }
            }
            (Spec::Bytes(_, max) | Spec::Payload(_, max), [a, b, c, d, length, tail @ ..])
                if *length <= max =>
            {
                identity([*a, *b])?;
                identity([*c, *d])?;
                if matches!(spec, Spec::Bytes(..)) {
                    let extra = *length % 8;
                    if length.div_ceil(8) != tail.len() as u64
                        || (extra != 0 && tail.last().is_some_and(|last| last >> (extra * 8) != 0))
                    {
                        return Err(Error::Invalid);
                    }
                } else {
                    let [flat, cell] = tail else {
                        return Err(Error::Invalid);
                    };
                    handle(*flat)?;
                    handle(*cell)?;
                    if flat == cell {
                        return Err(Error::Invalid);
                    }
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(receipt)
    }
}
