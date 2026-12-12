//! The 0x8004 transport prefix. A routed Request is classified by its
//! original authorized destination and sequence before the body is decoded.

use core::num::NonZeroU64;

use crate::{model::Handle, start::PROFILE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Request,
    Recall,
    Forget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Form {
    Register,
    Buffer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unknown,
    Invalid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selector {
    kind: Kind,
    form: Form,
}

impl Selector {
    pub const fn register(kind: Kind) -> Self {
        Self {
            kind,
            form: Form::Register,
        }
    }

    pub const BUFFER_REQUEST: Self = Self {
        kind: Kind::Request,
        form: Form::Buffer,
    };
    pub const BUFFER_RECALL: Self = Self {
        kind: Kind::Recall,
        form: Form::Buffer,
    };

    pub const fn word(self) -> u64 {
        let kind = match self.kind {
            Kind::Request => 1,
            Kind::Recall => 2,
            Kind::Forget => 3,
        };
        let form = match self.form {
            Form::Register => 0,
            Form::Buffer => 1,
        };
        (PROFILE << 48) | (kind << 40) | (form << 32)
    }

    pub fn decode(word: u64) -> Result<Self, Error> {
        if word >> 48 != PROFILE {
            return Err(Error::Unknown);
        }
        let kind = match (word >> 40) & 0xff {
            1 => Kind::Request,
            2 => Kind::Recall,
            3 => Kind::Forget,
            _ => return Err(Error::Unknown),
        };
        if word as u32 != 0 {
            return Err(Error::Invalid);
        }
        let form = match (word >> 32) & 0xff {
            0 => Form::Register,
            1 if kind != Kind::Forget => Form::Buffer,
            _ => return Err(Error::Invalid),
        };
        Ok(Self { kind, form })
    }

    pub const fn kind(self) -> Kind {
        self.kind
    }
    pub const fn form(self) -> Form {
        self.form
    }
}

/// The fixed routing words, available before the caller has accepted any
/// operation, interpreted any user address, or accessed Provider capacity.
pub struct Request {
    destination: Handle,
    sequence: NonZeroU64,
    form: Form,
    body: [u64; 4],
}

impl Request {
    pub fn capture(selector: Selector, words: [u64; 6]) -> Result<Self, Error> {
        if selector.kind != Kind::Request {
            return Err(Error::Invalid);
        }
        let [destination, sequence, first, second, third, fourth] = words;
        Ok(Self {
            destination: Handle::from_word(destination).ok_or(Error::Invalid)?,
            sequence: NonZeroU64::new(sequence).ok_or(Error::Invalid)?,
            form: selector.form,
            body: [first, second, third, fourth],
        })
    }

    pub const fn identity(&self) -> (Handle, NonZeroU64) {
        (self.destination, self.sequence)
    }

    /// Interpret the fixed register body after the original Route
    /// authorizes a new sequence. This is not service-level validation.
    pub fn register(&self) -> Result<(NonZeroU64, [u64; 3]), Error> {
        if self.form != Form::Register {
            return Err(Error::Invalid);
        }
        let [operation, first, second, third] = self.body;
        Ok((
            NonZeroU64::new(operation).ok_or(Error::Invalid)?,
            [first, second, third],
        ))
    }

    /// Check only the wire geometry. Valid numeric spans do not prove User
    /// access rights or a live backing mapping.
    pub fn buffers(&self) -> Result<Buffers, Error> {
        if self.form != Form::Buffer {
            return Err(Error::Invalid);
        }
        let [input, count, output, capacity] = self.body;
        if count < 16 {
            return Err(Error::Invalid);
        }
        let input = Buffer::decode(input, count)?.ok_or(Error::Invalid)?;
        let output = Buffer::decode(output, capacity)?;
        if output.is_some_and(|output| input.start < output.end && output.start < input.end) {
            return Err(Error::Invalid);
        }
        Ok(Buffers { input, output })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Buffer {
    start: u64,
    end: u64,
}

impl Buffer {
    /// Decode a span's integer geometry, without authorizing any access.
    pub fn decode(address: u64, bytes: u64) -> Result<Option<Self>, Error> {
        if address == 0 || bytes == 0 {
            return if address == 0 && bytes == 0 {
                Ok(None)
            } else {
                Err(Error::Invalid)
            };
        }
        if !address.is_multiple_of(8) || !bytes.is_multiple_of(8) {
            return Err(Error::Invalid);
        }
        Ok(Some(Self {
            start: address,
            end: address.checked_add(bytes).ok_or(Error::Invalid)?,
        }))
    }

    pub const fn range(self) -> core::ops::Range<u64> {
        self.start..self.end
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Buffers {
    pub input: Buffer,
    pub output: Option<Buffer>,
}

/// Public service-local operation 65283, in the exact Buffer/Ordinary/
/// Resolved form. The two captured words contain no service operands.
pub struct InspectRoute;

impl InspectRoute {
    pub const OPERATION: u64 = 65283;
    pub const INPUT: [u64; 2] = [Self::OPERATION, 0];
    pub const OUTPUT_BYTES: u64 = 5 * 8;

    /// Decode an already captured fixed request, not addresses or authority.
    pub fn capture(words: &[u64]) -> Result<Self, Error> {
        if words == Self::INPUT {
            Ok(Self)
        } else {
            Err(Error::Invalid)
        }
    }
}

/// Five-word InspectRoute result. It conveys only a description and never a
/// local handle, a new capability, or proof of a Route/Receipt pairing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InspectedRoute {
    pub identity: [u64; 2],
    pub contract: NonZeroU64,
    pub major: u16,
    pub minor: u16,
    pub class: crate::start::RouteClass,
}

impl InspectedRoute {
    pub const fn words(self) -> [u64; 5] {
        [
            self.identity[0],
            self.identity[1],
            self.contract.get(),
            ((self.major as u64) << 16) | self.minor as u64,
            self.class as u64,
        ]
    }
}

/// A candidate pair only. The caller must still resolve both words through
/// the same actual current binding and check the original typed rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Identify {
    pub receipt: Handle,
    pub route: Handle,
    pub required_mask: u8,
    pub inspect: bool,
}

impl Identify {
    const MODE: u64 = 2;

    pub const fn words(self) -> [u64; 6] {
        [
            self.receipt.word(),
            0,
            Self::MODE,
            self.route.word(),
            self.required_mask as u64,
            self.inspect as u64,
        ]
    }

    pub fn capture(selector: Selector, words: [u64; 6]) -> Result<Self, Error> {
        let [receipt, sequence, mode, route, required, inspect] = words;
        if selector.kind != Kind::Recall
            || selector.form != Form::Register
            || sequence != 0
            || mode != Self::MODE
            || !matches!(required, 1 | 3 | 5 | 7)
            || !(inspect == 0 || inspect == 1 && required == 7)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            receipt: Handle::from_word(receipt).ok_or(Error::Invalid)?,
            route: Handle::from_word(route).ok_or(Error::Invalid)?,
            required_mask: required as u8,
            inspect: inspect != 0,
        })
    }
}

/// Receipt operations use a separate selector and never decode a service body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Receipt {
    Identify(Identify),
    Access(ReceiptAccess),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceiptOperation {
    Poll,
    Wait,
    Forget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiptAccess {
    pub receipt: Handle,
    pub sequence: u64,
    pub operation: ReceiptOperation,
    pub form: Form,
    pub output: Option<Buffer>,
}

impl Receipt {
    /// Validate only the register shape and span geometry. The authorized
    /// history classifies the sequence, including zero, after lookup.
    pub fn capture(selector: Selector, words: [u64; 6]) -> Result<Self, Error> {
        let [receipt, sequence, mode, address, capacity, reserved] = words;
        let operation = match (selector.kind, mode) {
            (Kind::Recall, Identify::MODE) => {
                return Identify::capture(selector, words).map(Self::Identify);
            }
            (Kind::Recall, 0) => ReceiptOperation::Poll,
            (Kind::Recall, 1) => ReceiptOperation::Wait,
            (Kind::Forget, 0) => ReceiptOperation::Forget,
            _ => return Err(Error::Invalid),
        };
        if reserved != 0 || (selector.form == Form::Register && (address != 0 || capacity != 0)) {
            return Err(Error::Invalid);
        }
        Ok(Self::Access(ReceiptAccess {
            receipt: Handle::from_word(receipt).ok_or(Error::Invalid)?,
            sequence,
            operation,
            form: selector.form,
            output: Buffer::decode(address, capacity)?,
        }))
    }
}
