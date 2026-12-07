//! The one retained decision and its observable result.
use super::{DEADLINE_MEMBER, WaitError};

/// The unique result of a direct source wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitOutcome {
    /// The original source condition was eligible at resolution.
    Event,
    TimedOut,
    SourceShut,
    Cancelled,
}

/// The first result of a wait and the input position of its winning source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaitResult {
    pub outcome: WaitOutcome,
    pub source: Option<u8>,
}

/// The source position is not a deadline member or an arbitrary byte.
#[derive(Clone, Copy)]
pub(crate) struct SourceIndex(u8);

impl SourceIndex {
    fn new(index: u8) -> Result<Self, WaitError> {
        if index < DEADLINE_MEMBER {
            Ok(Self(index))
        } else {
            Err(WaitError::State)
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Cancellation {
    Source(SourceIndex),
    Target,
}

/// The one stored decision. The outward result is a projection, not a
/// separately mutable outcome/source pair.
#[derive(Clone, Copy)]
pub(crate) enum Decision {
    Event { source: SourceIndex },
    SourceShut { source: SourceIndex },
    TimedOut,
    Cancelled(Cancellation),
}

impl Decision {
    pub(crate) fn from_source(index: u8, outcome: WaitOutcome) -> Result<Self, WaitError> {
        let source = SourceIndex::new(index)?;
        match outcome {
            WaitOutcome::Event => Ok(Self::Event { source }),
            WaitOutcome::SourceShut => Ok(Self::SourceShut { source }),
            WaitOutcome::Cancelled => Ok(Self::Cancelled(Cancellation::Source(source))),
            WaitOutcome::TimedOut => Err(WaitError::State),
        }
    }

    pub(crate) fn result(self) -> WaitResult {
        let (outcome, source) = match self {
            Self::Event { source } => (WaitOutcome::Event, Some(source.0)),
            Self::SourceShut { source } => (WaitOutcome::SourceShut, Some(source.0)),
            Self::TimedOut => (WaitOutcome::TimedOut, None),
            Self::Cancelled(Cancellation::Source(source)) => {
                (WaitOutcome::Cancelled, Some(source.0))
            }
            Self::Cancelled(Cancellation::Target) => (WaitOutcome::Cancelled, None),
        };
        WaitResult { outcome, source }
    }
}
