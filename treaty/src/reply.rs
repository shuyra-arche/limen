//! Independent fields of a routed return. A copy failure can accompany a
//! completed operation. Decode the entire tag before interpreting the body.

use crate::routing::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transport {
    Ok,
    Unknown,
    Invalid,
    Denied,
    Stale,
    Busy,
    Capacity,
    Expired,
    AlreadyPublished,
    InvalidSequence,
    Address,
    OutputSize,
    Unsupported,
    Interrupted,
    NotAdmitted,
    Deadline,
    BudgetExhausted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Unobserved,
    Received,
    Admitted,
    Rejected,
    Done,
    Failed,
    Forgotten,
    Unpublished,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Guarantee {
    None,
    Pending,
    Met,
    Lost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tag {
    pub transport: Transport,
    pub phase: Phase,
    pub guarantee: Guarantee,
}

impl Tag {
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
