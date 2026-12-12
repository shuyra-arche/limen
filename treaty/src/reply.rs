//! Independent fields of a routed return. A copy failure can accompany a
//! completed operation. Decode the entire tag before interpreting the body.

use crate::routing::{Error, Kind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transport {
    Ok = 0,
    Unknown = 1,
    Invalid = 2,
    Denied = 3,
    Stale = 4,
    Busy = 5,
    Capacity = 6,
    Expired = 7,
    AlreadyPublished = 8,
    InvalidSequence = 9,
    Address = 10,
    OutputSize = 11,
    Unsupported = 12,
    Interrupted = 13,
    NotAdmitted = 14,
    Deadline = 15,
    BudgetExhausted = 16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Unobserved = 0,
    Received = 1,
    Admitted = 2,
    Rejected = 3,
    Done = 4,
    Failed = 5,
    Forgotten = 6,
    /// The authorized history saw the exact next sequence. No slot is reserved.
    Unpublished = 7,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Guarantee {
    None = 0,
    Pending = 1,
    Met = 2,
    Lost = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tag {
    pub transport: Transport,
    pub phase: Phase,
    pub guarantee: Guarantee,
}

impl Tag {
    pub const fn new(transport: Transport, phase: Phase) -> Self {
        Self {
            transport,
            phase,
            guarantee: Guarantee::None,
        }
    }

    pub const fn encode(self) -> u64 {
        self.transport as u64 | ((self.phase as u64) << 16) | ((self.guarantee as u64) << 24)
    }

    pub const fn with_transport(self, transport: Transport) -> Self {
        Self { transport, ..self }
    }

    /// Evidence for an ordinary Request or a Poll/Wait, never Identify.
    /// A transport failure alone says nothing about publication.
    pub fn confirms_unpublished(self, kind: Kind, words: [u64; 2]) -> bool {
        use Transport::*;
        self.phase == Phase::Unpublished
            && self.guarantee == Guarantee::None
            && words == [0, 0]
            && match kind {
                Kind::Request => matches!(
                    self.transport,
                    Invalid
                        | Denied
                        | Stale
                        | Busy
                        | Capacity
                        | Address
                        | Unsupported
                        | NotAdmitted
                        | Deadline
                        | BudgetExhausted
                ),
                Kind::Recall => self.transport == Ok,
                Kind::Forget => false,
            }
    }

    /// The guarantee match includes the reserved high bits, which must be zero.
    pub fn decode(word: u64) -> Result<Self, Error> {
        let transport = match word & 0xffff {
            0 => Transport::Ok,
            1 => Transport::Unknown,
            2 => Transport::Invalid,
            3 => Transport::Denied,
            4 => Transport::Stale,
            5 => Transport::Busy,
            6 => Transport::Capacity,
            7 => Transport::Expired,
            8 => Transport::AlreadyPublished,
            9 => Transport::InvalidSequence,
            10 => Transport::Address,
            11 => Transport::OutputSize,
            12 => Transport::Unsupported,
            13 => Transport::Interrupted,
            14 => Transport::NotAdmitted,
            15 => Transport::Deadline,
            16 => Transport::BudgetExhausted,
            _ => return Err(Error::Invalid),
        };
        let phase = match (word >> 16) & 0xff {
            0 => Phase::Unobserved,
            1 => Phase::Received,
            2 => Phase::Admitted,
            3 => Phase::Rejected,
            4 => Phase::Done,
            5 => Phase::Failed,
            6 => Phase::Forgotten,
            7 => Phase::Unpublished,
            _ => return Err(Error::Invalid),
        };
        let guarantee = match word >> 24 {
            0 => Guarantee::None,
            1 => Guarantee::Pending,
            2 => Guarantee::Met,
            3 => Guarantee::Lost,
            _ => return Err(Error::Invalid),
        };
        Ok(Self {
            transport,
            phase,
            guarantee,
        })
    }
}
