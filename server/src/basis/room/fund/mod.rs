//! Joint Room admission and departure for the original funded participant.

use core::time::Duration;

use super::{Error, LeaveDestination, LeaveRequest, Occupancy, Placement, Queue, Room, UnitId};
use crate::metal::{
    chrono::treaty::MeterReceipt,
    processor::treaty::{LeaveReceipt, ProcessorId},
};

mod period;
pub(in crate::basis::room) use period::Periods;
pub use period::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};

impl<const CAPACITY: usize> Room<CAPACITY> {
    pub(in crate::basis) fn attach_fund(
        &mut self,
        processor: ProcessorId,
        fund: usize,
        quota: Duration,
        records: &'static mut [PeriodRecord],
    ) -> Result<(), (Error, &'static mut [PeriodRecord])> {
        if quota.is_zero() || !PeriodRecord::accepts(records) {
            return Err((Error::Timing, records));
        }
        if let Err(error) = self.attach(processor) {
            return Err((error, records));
        }
        let index = self.participation(processor).expect("attached Fund");
        let participant = self.participants[index.0].as_mut().expect("participant");
        participant.queue = Queue::Funded(fund);
        participant.periods = Some(Periods::new(fund, quota, records));
        Ok(())
    }

    pub(in crate::basis) fn funded_period(
        &self,
        processor: ProcessorId,
        fund: usize,
    ) -> Result<PeriodKey, Error> {
        let index = self.available(processor, Queue::Funded(fund))?;
        self.periods(index).key()
    }

    pub(in crate::basis) fn closed_period(
        &self,
        processor: ProcessorId,
        fund: usize,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let index = self.available(processor, Queue::Funded(fund))?;
        self.periods(index).closed(key)
    }

    pub(in crate::basis) fn advance_period(
        &mut self,
        processor: ProcessorId,
        fund: usize,
        expected: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let index = self.available(processor, Queue::Funded(fund))?;
        self.periods_mut(index).advance(expected)
    }

    pub(in crate::basis) fn funded_candidate(
        &self,
        processor: ProcessorId,
        fund: usize,
        ceiling: Duration,
    ) -> Result<Option<(UnitId, PeriodKey)>, Error> {
        let queue = Queue::Funded(fund);
        let Some(unit) = self.candidate_for(processor, queue)? else {
            return Ok(None);
        };
        let index = self.available(processor, queue)?;
        let reservation = self.periods(index).reserve(ceiling)?;
        Ok(Some((unit, reservation.key())))
    }

    pub(in crate::basis) fn occupy_funded(
        &mut self,
        processor: ProcessorId,
        fund: usize,
        unit: UnitId,
        expected: PeriodKey,
        ceiling: Duration,
    ) -> Result<Occupancy, Error> {
        let queue = Queue::Funded(fund);
        let index = self.available(processor, queue)?;
        let periods = self.periods(index);
        if periods.key()? != expected {
            return Err(Error::Gone);
        }
        let reservation = periods.reserve(ceiling)?;
        let occupancy = self.occupy_for(processor, unit, queue, true)?;
        self.periods_mut(index).charge(occupancy, reservation);
        Ok(occupancy)
    }

    /// A new destination is supplied for a stop or terminal return.
    /// None consumes only an already published Wait and a cooperative Leave.
    pub(in crate::basis) fn settle_funded(
        &mut self,
        fund: usize,
        leave: LeaveReceipt<Occupancy>,
        meter: &MeterReceipt<Occupancy>,
        destination: Option<LeaveDestination>,
    ) -> Result<ChargeSettlement, Error> {
        let occupancy = leave.occupancy();
        let index = occupancy.participation;
        let slot = self.active(occupancy)?;
        if self.participants[index.0]
            .as_ref()
            .expect("participant")
            .queue
            != Queue::Funded(fund)
        {
            return Err(Error::Gone);
        }
        if meter.occupancy() != occupancy {
            return Err(Error::Gone);
        }
        if leave.unused() != meter.is_unused() || leave.discarded() {
            return Err(Error::State);
        }
        let evidence = meter.evidence().ok_or(Error::Timing)?;
        let settlement = self.periods(index).settlement(occupancy, evidence)?;
        match (leave.suspended() || leave.unused(), destination) {
            (true, Some(LeaveDestination::Ready)) => {
                self.request_leave(occupancy, LeaveDestination::Ready)?;
            }
            (false, Some(LeaveDestination::Release)) => {
                self.request_leave(occupancy, LeaveDestination::Release)?;
            }
            (false, None) => {
                let entry = self.units[slot].as_ref().expect("occupied Unit");
                if !matches!(
                    entry.placement,
                    Placement::Occupied {
                        leave: Some(LeaveRequest::Wait { .. }),
                        ..
                    }
                ) {
                    return Err(Error::State);
                }
            }
            _ => return Err(Error::State),
        }
        self.commit_leave(leave).expect("exact funded departure");
        self.periods_mut(index).settle(settlement);
        Ok(settlement)
    }

    fn periods(&self, id: super::ParticipationId) -> &Periods {
        self.participants[id.0]
            .as_ref()
            .and_then(|p| p.periods.as_ref())
            .expect("funded participant")
    }

    fn periods_mut(&mut self, id: super::ParticipationId) -> &mut Periods {
        self.participants[id.0]
            .as_mut()
            .and_then(|p| p.periods.as_mut())
            .expect("funded participant")
    }
}
