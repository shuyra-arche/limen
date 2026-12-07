//! Logical publication and terminal decisions, independent of machine material.

use super::Error;
use crate::metal::identity::treaty::Slot;
use limen_treaty::model::InternalAddress;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Faulted(ExecutionFault),
    Returned { value: u64 },
    Cancelled,
}

/// The normalized value an observer may keep after all machine state is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecutionFault {
    pub instruction: Option<InternalAddress>,
    pub cause: ExecutionCause,
    pub reason: FaultReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionCause {
    Page,
    Access,
    Misaligned,
    IllegalInstruction,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultReason {
    Unsupported,
    MissingInformation,
    InspectionUnavailable,
    NoRecoveryPath,
    DeliveryUnavailable,
    SourceShut,
    TimedOut,
    HandlerGone,
}

impl ExecutionFault {
    /// The captured instruction and fault address belong to supervisor Work.
    /// They remain available to its trusted dispatcher in the machine report.
    pub(crate) fn kernel_page(reason: FaultReason) -> Self {
        Self {
            instruction: None,
            cause: ExecutionCause::Page,
            reason,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lifecycle {
    Living,
    Ending,
    Ended(End),
}

pub(super) enum State<Execution> {
    Vacant(Option<Slot>),
    Reserved,
    Retired,
    Living(Execution),
    Ending { end: End, execution: Execution },
    Ended(End),
}

impl<Execution> State<Execution> {
    pub(super) fn lifecycle(&self) -> Result<Lifecycle, Error> {
        match self {
            Self::Living(_) => Ok(Lifecycle::Living),
            Self::Ending { .. } => Ok(Lifecycle::Ending),
            Self::Ended(end) => Ok(Lifecycle::Ended(*end)),
            Self::Vacant(_) | Self::Reserved | Self::Retired => Err(Error::Gone),
        }
    }

    pub(super) fn begin_end(&mut self, end: End) -> Result<(), Error> {
        match self {
            Self::Living(_) => {}
            Self::Ending { end: accepted, .. } | Self::Ended(accepted) if *accepted == end => {
                return Ok(());
            }
            _ => return Err(Error::NotLive),
        }
        let Self::Living(execution) = core::mem::replace(self, Self::Vacant(None)) else {
            unreachable!()
        };
        *self = Self::Ending { end, execution };
        Ok(())
    }

    /// Called under the record owner's protection after its actual external
    /// obligations have settled. The caller must return the original material
    /// before making the protected End observable.
    pub(super) fn finish_end(&mut self) -> Result<Option<Execution>, Error> {
        let end = match self {
            Self::Ending { end, .. } => *end,
            Self::Ended(_) => return Ok(None),
            _ => return Err(Error::NotEnding),
        };
        let Self::Ending { execution, .. } = core::mem::replace(self, Self::Ended(end)) else {
            unreachable!()
        };
        Ok(Some(execution))
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/lifecycle.rs"]
mod tests;
