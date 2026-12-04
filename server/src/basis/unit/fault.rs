//! Prepaid continuation metadata for one RV64 Unit, across actual departures.
use super::UnitId;
use crate::{
    basis::{
        nest::{ContextPermit, FaultNotice, RecoveryAttempt},
        pend::HoldingAccess,
        room::Occupancy,
        sign::{DeadlineId, SignId},
    },
    metal::{processor::treaty::PageFaultReport, sync::treaty::TurnLock},
};

pub struct FaultSlot(pub(crate) TurnLock<Option<FaultContinuation>>);

#[derive(Clone, Copy)]
pub(crate) struct FaultContinuation {
    pub unit: UnitId,
    pub span: crate::basis::nest::SpanId,
    pub permit: HoldingAccess<ContextPermit>,
    pub deadline: u64,
    pub sign: SignId,
    pub step: FaultStep,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct FaultWait {
    pub notice: FaultNotice,
    pub registration: DeadlineId,
    pub report: PageFaultReport,
}

#[derive(Clone, Copy)]
pub(crate) enum FaultStep {
    Bound,
    Submitted(FaultNotice),
    Armed(FaultWait),
    Checking(FaultWait),
    Restoring {
        wait: FaultWait,
        occupancy: Occupancy,
    },
    Entered(FaultNotice),
}

impl FaultStep {
    pub(crate) fn notice(self) -> Option<FaultNotice> {
        match self {
            Self::Bound => None,
            Self::Submitted(notice) | Self::Entered(notice) => Some(notice),
            Self::Armed(wait) | Self::Checking(wait) | Self::Restoring { wait, .. } => {
                Some(wait.notice)
            }
        }
    }

    pub(crate) fn parked(self) -> Option<FaultWait> {
        match self {
            Self::Armed(wait) | Self::Checking(wait) => Some(wait),
            _ => None,
        }
    }
}

impl FaultSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn request(&self) -> Result<Option<RecoveryAttempt>, super::Error> {
        Ok(self
            .0
            .acquire(|s| s.and_then(|r| r.step.notice().map(|n| n.attempt)))?)
    }

    /// A cleanup handoff names the original Unit. Slot storage can be reused
    /// while that handoff is outside its Turns cancelling the original request.
    pub fn request_for(&self, unit: UnitId) -> Result<Option<RecoveryAttempt>, super::Error> {
        Ok(self.0.acquire(|s| {
            s.filter(|r| r.unit == unit)
                .and_then(|r| r.step.notice().map(|n| n.attempt))
        })?)
    }

    /// Observe the occupancy restoring a parked fault until Metal reports the
    /// corresponding actual departure. This observation cannot authorize entry.
    pub fn restoring(&self) -> Result<Option<Occupancy>, super::Error> {
        Ok(self.0.acquire(|s| match s.map(|r| r.step) {
            Some(FaultStep::Restoring { occupancy, .. }) => Some(occupancy),
            _ => None,
        })?)
    }
}

impl Default for FaultSlot {
    fn default() -> Self {
        Self::new()
    }
}
