//! Prepaid continuation metadata for one Unit, across actual departures.
use super::super::{Error, Pool, State, UnitId};
use crate::basis::unit::KernelBinding;
use {
    crate::{
        basis::{
            nest::{DeckPermit, FaultNotice, RecoveryAttempt},
            pend::HoldingAccess,
            room::Occupancy,
            sign::{DeadlineId, SignId},
        },
        utils::sync::treaty::{TurnAccess, TurnLock, TurnPlan, TurnPlanError},
    },
    metal::processor::treaty::{LeaveReceipt, PageFaultReport},
};

pub struct FaultSlot(TurnLock<Option<FaultContinuation>>);

#[derive(Clone, Copy)]
pub(crate) struct FaultContinuation {
    pub unit: UnitId,
    pub span: crate::basis::nest::SpanId,
    pub permit: HoldingAccess<DeckPermit>,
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

    pub(crate) fn plan<'object>(
        &'object self,
        plan: &mut TurnPlan<'object, '_>,
    ) -> Result<(), TurnPlanError> {
        plan.insert(&self.0)
    }

    /// Reserve nothing if this original supply already serves another Unit.
    pub(crate) fn check_vacant(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if held
            .access(&self.0)
            .expect("original fault protection")
            .is_some()
        {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    /// An observation of the exact original continuation, not authority.
    pub(crate) fn snapshot(&self, unit: UnitId) -> Result<FaultContinuation, Error> {
        self.0.acquire(|state| {
            state
                .filter(|record| record.unit == unit)
                .ok_or(Error::Gone)
        })?
    }

    pub(crate) fn observe(
        &self,
        held: &mut TurnAccess<'_>,
        unit: UnitId,
    ) -> Result<FaultContinuation, Error> {
        held.access(&self.0)
            .expect("original fault protection")
            .filter(|record| record.unit == unit)
            .ok_or(Error::Gone)
    }

    // Cross revalidates the original phase before the external effect under
    // this same Turn. These commits are infallible after that validation.
    fn original<'held>(
        &'held self,
        held: &'held mut TurnAccess<'_>,
        unit: UnitId,
    ) -> &'held mut FaultContinuation {
        let record = held
            .access(&self.0)
            .expect("original fault protection")
            .as_mut()
            .expect("original fault continuation");
        assert_eq!(record.unit, unit);
        record
    }

    pub(crate) fn submitted(&self, held: &mut TurnAccess<'_>, notice: FaultNotice) {
        let record = self.original(held, notice.occupancy.unit());
        assert!(matches!(record.step, FaultStep::Bound));
        record.step = FaultStep::Submitted(notice);
    }

    pub(crate) fn arm(&self, held: &mut TurnAccess<'_>, wait: FaultWait) {
        let record = self.original(held, wait.notice.occupancy.unit());
        assert!(matches!(record.step, FaultStep::Submitted(notice) if notice == wait.notice));
        record.step = FaultStep::Armed(wait);
    }

    pub(crate) fn redeliver(
        &self,
        held: &mut TurnAccess<'_>,
        original: FaultWait,
        next: FaultNotice,
    ) {
        let record = self.original(held, original.notice.occupancy.unit());
        assert!(matches!(record.step, FaultStep::Armed(wait) if wait == original));
        assert!(next.occupancy == original.notice.occupancy);
        record.step = FaultStep::Armed(FaultWait {
            notice: next,
            ..original
        });
    }

    pub(crate) fn checking(&self, held: &mut TurnAccess<'_>, wait: FaultWait) {
        let record = self.original(held, wait.notice.occupancy.unit());
        assert!(record.step.parked() == Some(wait));
        record.step = FaultStep::Checking(wait);
    }

    pub(crate) fn rearm(
        &self,
        held: &mut TurnAccess<'_>,
        original: FaultWait,
        registration: DeadlineId,
    ) {
        let record = self.original(held, original.notice.occupancy.unit());
        assert!(record.step.parked() == Some(original));
        record.step = FaultStep::Armed(FaultWait {
            registration,
            ..original
        });
    }

    pub(crate) fn restore(&self, held: &mut TurnAccess<'_>, wait: FaultWait, occupancy: Occupancy) {
        let record = self.original(held, wait.notice.occupancy.unit());
        assert!(matches!(record.step, FaultStep::Checking(original) if original == wait));
        assert_eq!(occupancy.unit(), record.unit);
        record.step = FaultStep::Restoring { wait, occupancy };
    }

    /// The caller has verified the exact actual native departure.
    pub(crate) fn complete_restore(
        &self,
        wait: FaultWait,
        receipt: LeaveReceipt<Occupancy>,
    ) -> Result<(), Error> {
        let occupancy = receipt.occupancy();
        assert!(!receipt.unused());
        self.0.acquire(|state| {
            let record = state
                .as_mut()
                .expect("original fault retained across entry");
            assert_eq!(record.unit, occupancy.unit());
            assert!(
                matches!(record.step, FaultStep::Restoring { wait: original, occupancy: entered }
                    if original == wait && entered == occupancy)
            );
            record.step = FaultStep::Entered(wait.notice);
        })?;
        Ok(())
    }

    pub fn request(&self) -> Result<Option<RecoveryAttempt>, Error> {
        Ok(self
            .0
            .acquire(|s| s.and_then(|r| r.step.notice().map(|n| n.attempt)))?)
    }

    /// A cleanup handoff names the original Unit. Slot storage can be reused
    /// while that handoff is outside its Turns cancelling the original request.
    pub fn request_for(&self, unit: UnitId) -> Result<Option<RecoveryAttempt>, Error> {
        Ok(self.0.acquire(|s| {
            s.filter(|r| r.unit == unit)
                .and_then(|r| r.step.notice().map(|n| n.attempt))
        })?)
    }

    /// Observe the occupancy restoring a parked fault until Metal reports the
    /// corresponding actual departure. This observation cannot authorize entry.
    pub fn restoring(&self) -> Result<Option<Occupancy>, Error> {
        Ok(self.0.acquire(|s| match s.map(|r| r.step) {
            Some(FaultStep::Restoring { occupancy, .. }) => Some(occupancy),
            _ => None,
        })?)
    }
}

impl<Entry: 'static, Native: 'static, Material: 'static, Supply>
    Pool<KernelBinding<Entry, Native>, Material, Supply>
{
    /// Establish both ends under the original joint Turn, after Cross checks
    /// the current occupancy and native binding.
    pub(crate) fn bind_fault(
        &self,
        held: &mut TurnAccess<'_>,
        unit: UnitId,
        slot: &'static FaultSlot,
        span: crate::basis::nest::SpanId,
        permit: HoldingAccess<DeckPermit>,
        deadline: u64,
        sign: SignId,
    ) -> Result<(), Error> {
        let (units, state) = held
            .access_pair(&self.state, &slot.0)
            .expect("Unit and original fault protection");
        let State::Living(bound) = &mut units.record(unit)?.state else {
            return Err(Error::NotLive);
        };
        assert!(bound.binding.fault.is_none(), "validated unbound Unit");
        if state.is_some() {
            return Err(Error::Capacity);
        }
        bound.binding.fault = Some(slot);
        *state = Some(FaultContinuation {
            unit,
            span,
            permit,
            deadline,
            sign,
            step: FaultStep::Bound,
        });
        Ok(())
    }

    /// Remove both ends only after the original fault request has settled.
    pub(crate) fn retire_fault(
        &self,
        held: &mut TurnAccess<'_>,
        unit: UnitId,
        slot: &'static FaultSlot,
    ) -> Result<(), Error> {
        let (units, state) = held
            .access_pair(&self.state, &slot.0)
            .expect("Unit and original fault protection");
        let State::Ending { execution, .. } = &mut units.record(unit)?.state else {
            return Err(Error::NotEnding);
        };
        let Some(original) = execution.binding.fault else {
            return Ok(());
        };
        if !core::ptr::eq(original, slot) {
            return Err(Error::Gone);
        }
        assert!(state.is_some_and(|record| record.unit == unit));
        execution.binding.fault = None;
        *state = None;
        Ok(())
    }
}

impl Default for FaultSlot {
    fn default() -> Self {
        Self::new()
    }
}
