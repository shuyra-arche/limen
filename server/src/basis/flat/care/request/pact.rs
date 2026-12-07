//! Exact control responsibilities retained by the original maintenance request.
use crate::basis::flat::care::control::ControlObservation;

/// Only a bilateral Pact can hand control to a consented successor.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Duty {
    Pact(Pact),
    Candidate(ControlObservation),
    Delete(ControlObservation),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Pact {
    Original {
        current: ControlObservation,
        successor: ControlObservation,
    },
    TakenOver(ControlObservation),
}

impl Duty {
    pub(in crate::basis::flat) fn current(self) -> ControlObservation {
        match self {
            Self::Pact(Pact::Original { current, .. } | Pact::TakenOver(current))
            | Self::Candidate(current)
            | Self::Delete(current) => current,
        }
    }

    pub(super) fn taken_over(self) -> bool {
        matches!(self, Self::Pact(Pact::TakenOver(_)))
    }
}
