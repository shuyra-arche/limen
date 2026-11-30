//! The exact current controller of an original physical maintenance round.

use crate::basis::pend::{
    HoldingIdentity,
    first_issue::{IssueId, ReceiveId},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) enum ControlRef {
    Holding(HoldingIdentity),
    Issued { receive: ReceiveId, issue: IssueId },
}
