//! Original funded participant and its logical Charge / Period transitions.

use core::time::Duration;

use super::{
    Error, FundId, LeaveDestination, LeaveRequest, Occupancy, ParticipationId, Placement,
    RoomState, state::Participant,
};
use crate::{
    basis::{
        sign::SignId,
        unit::{Queue, UnitId},
    },
    metal::{chrono::treaty::DurationBounds, processor::treaty::ProcessorId},
};

#[cfg(limen_target)]
mod execution;
mod period;
mod schedule;
use period::Periods;
pub use period::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};
pub(crate) use schedule::Schedule;

pub(crate) struct Fund {
    pub(crate) schedule: Schedule<'static>,
    pub(crate) sign: SignId,
    periods: Periods,
}

#[derive(Clone, Copy)]
enum Departure {
    Resumable,
    Returned,
}

impl RoomState {
    pub(crate) fn attach_fund(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        schedule: Schedule<'static>,
        sign: SignId,
        records: &'static mut [PeriodRecord],
    ) {
        let mut participant = Participant::new(processor, fund.participant.round);
        participant.queue = Queue::Funded(fund);
        let periods = Periods::new(fund, schedule.quota, records);
        participant.fund = Some(Fund {
            schedule,
            sign,
            periods,
        });
        self.install_participant(fund.participant, participant);
    }

    pub(crate) fn fund(&self, processor: ProcessorId, id: FundId) -> Result<&Fund, Error> {
        let slot = self
            .participants
            .get(id.participant.slot)
            .and_then(Option::as_ref)
            .filter(|slot| slot.processor == processor && slot.queue == Queue::Funded(id))
            .ok_or(Error::Gone)?;
        Ok(slot.fund.as_ref().expect("funded participant"))
    }

    pub(crate) fn check_funded(&self, id: FundId, occupancy: Occupancy) -> Result<(), Error> {
        self.active(occupancy)?;
        self.fund(occupancy.processor, id)?;
        if id.participant != occupancy.participation {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(crate) fn funded_period(
        &self,
        processor: ProcessorId,
        fund: FundId,
    ) -> Result<PeriodKey, Error> {
        self.fund(processor, fund)?;
        let index = self.available(processor, Queue::Funded(fund))?;
        self.periods(index).key()
    }

    pub(crate) fn closed_period(
        &self,
        processor: ProcessorId,
        fund: FundId,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        self.fund(processor, fund)?;
        let index = self.available(processor, Queue::Funded(fund))?;
        self.periods(index).closed(key)
    }

    pub(crate) fn advance_period(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        expected: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let index = self.available(processor, Queue::Funded(fund))?;
        self.periods_mut(index).advance(expected)
    }

    pub(crate) fn funded_candidate(
        &self,
        processor: ProcessorId,
        fund: FundId,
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

    pub(crate) fn occupy_funded(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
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

    // Validate the original Fund before looking at either machine receipt.
    fn funded_departure(&self, fund: FundId, occupancy: Occupancy) -> Result<usize, Error> {
        let index = occupancy.participation;
        let slot = self.active(occupancy)?;
        if self.participants[index.slot]
            .as_ref()
            .expect("participant")
            .queue
            != Queue::Funded(fund)
        {
            return Err(Error::Gone);
        }
        Ok(slot)
    }

    /// Commit the original logical departure and its exact Charge together.
    /// Native callers validate the real Leave and Meter before entering here.
    fn commit_funded(
        &mut self,
        occupancy: Occupancy,
        slot: usize,
        evidence: DurationBounds,
        departure: Departure,
        destination: Option<LeaveDestination>,
    ) -> Result<ChargeSettlement, Error> {
        let index = occupancy.participation;
        let settlement = self.periods(index).settlement(occupancy, evidence)?;
        match (departure, destination) {
            (Departure::Resumable, Some(LeaveDestination::Ready)) => {
                self.request_leave(occupancy, LeaveDestination::Ready)?;
            }
            (Departure::Returned, Some(LeaveDestination::Release)) => {
                self.request_leave(occupancy, LeaveDestination::Release)?;
            }
            (Departure::Returned, None) => {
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
        self.commit_leave(occupancy)
            .expect("exact funded departure");
        self.periods_mut(index).settle(settlement);
        Ok(settlement)
    }

    fn periods(&self, id: ParticipationId) -> &Periods {
        self.participants[id.slot]
            .as_ref()
            .and_then(|p| p.fund.as_ref().map(|fund| &fund.periods))
            .expect("funded participant")
    }

    fn periods_mut(&mut self, id: ParticipationId) -> &mut Periods {
        self.participants[id.slot]
            .as_mut()
            .and_then(|p| p.fund.as_mut().map(|fund| &mut fund.periods))
            .expect("funded participant")
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/room/fund.rs"]
mod tests;
