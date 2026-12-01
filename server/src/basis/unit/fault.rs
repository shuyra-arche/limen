//! Prepaid continuation metadata for one RV64 Unit, across actual departures.
use super::UnitId;
use crate::{
    basis::{
        copy::FaultNotice,
        nest::{ContextPermit, RecoveryAttempt},
        pend::HoldingAccess,
        sign::{SignId, TockId},
    },
    metal::sync::treaty::TurnLock,
};

pub struct FaultSlot(pub(crate) TurnLock<Option<FaultContinuation>>);
#[derive(Clone, Copy)]
pub(crate) struct FaultContinuation {
    pub unit: UnitId,
    pub span: crate::basis::nest::SpanId,
    pub permit: HoldingAccess<ContextPermit>,
    pub deadline: u64,
    pub sign: SignId,
    pub wait: Option<(TockId, crate::metal::processor::treaty::PageFaultReport)>,
    pub notice: Option<FaultNotice>,
}
impl FaultSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }
    pub fn request(&self) -> Result<Option<RecoveryAttempt>, super::Error> {
        Ok(self
            .0
            .acquire(|s| s.and_then(|r| r.notice.map(|n| n.attempt)))?)
    }
}
impl Default for FaultSlot {
    fn default() -> Self {
        Self::new()
    }
}
