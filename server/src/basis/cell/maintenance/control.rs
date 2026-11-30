//! Exact control identity retained by the original physical round.

use crate::basis::pend::{
    ErasedLocator,
    first_issue::{ErasedReference, IssueId},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) enum ControlRef {
    Ordinary(ErasedLocator),
    Recovery(ErasedReference, IssueId),
}

impl ControlRef {
    pub(super) fn same_authority(self, other: Self) -> bool {
        match (self, other) {
            (Self::Ordinary(left), Self::Ordinary(right)) => left.pend_id() == right.pend_id(),
            _ => self == other,
        }
    }
}
