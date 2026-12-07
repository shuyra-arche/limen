//! Candidate or published Resident of one Holding.
use super::{DecisionId, Version};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Publication {
    pub decision: DecisionId,
    pub version: Version,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Residence {
    Candidate,
    Resident(Publication),
}
