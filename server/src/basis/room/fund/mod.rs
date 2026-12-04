//! Original funded participant and its logical Charge / Period transitions.

use core::time::Duration;

use super::{
    DispatchCandidate, Error, FundId, LeaveDestination, LeaveRequest, Occupancy, ParticipationId,
    Placement, RoomState, state::Participant,
};
use crate::{
    basis::{sign::SignId, unit::Queue},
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
    accepting_units: bool,
}

/// Stack retained by the last settled funded departure of this admission.
/// A reservation returned unused leaves the previous stack unchanged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FundedStack {
    Unentered,
    Interrupted,
    Deadline,
}

#[derive(Clone, Copy)]
enum Departure {
    Interrupted,
    Unused,
    Returned,
    Deadline,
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
            accepting_units: true,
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

    pub(super) fn check_funded_admission(&self, id: FundId) -> Result<(), Error> {
        let participant = self
            .participants
            .get(id.participant.slot)
            .and_then(Option::as_ref)
            .filter(|participant| participant.queue == Queue::Funded(id))
            .ok_or(Error::Gone)?;
        let fund = participant.fund.as_ref().expect("funded participation");
        if !fund.accepting_units || fund.periods.exhausted() {
            return Err(Error::State);
        }
        Ok(())
    }

    pub(crate) fn begin_fund_detach(&mut self, id: FundId) -> Result<(), Error> {
        let participant = self
            .participants
            .get_mut(id.participant.slot)
            .and_then(Option::as_mut)
            .filter(|participant| participant.queue == Queue::Funded(id))
            .ok_or(Error::Gone)?;
        participant
            .fund
            .as_mut()
            .expect("funded participation")
            .accepting_units = false;
        Ok(())
    }

    pub(crate) fn retiring_stack(
        &self,
        processor: ProcessorId,
        id: FundId,
        original: Occupancy,
    ) -> Result<FundedStack, Error> {
        let fund = self.fund(processor, id)?;
        if original.participation != id.participant || original.processor != processor {
            return Err(Error::Gone);
        }
        if fund.accepting_units || fund.periods.has_charge() {
            return Err(Error::Busy);
        }
        let slot = self.check_ready_after(original)?;
        Ok(self.units[slot].as_ref().expect("exact Ready").funded_stack)
    }

    pub(crate) fn check_fund_detach(
        &self,
        processor: ProcessorId,
        id: FundId,
    ) -> Result<(), Error> {
        let fund = self.fund(processor, id)?;
        if fund.accepting_units
            || fund.periods.has_charge()
            || self
                .units
                .iter()
                .flatten()
                .any(|entry| entry.queue == Queue::Funded(id))
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// The same guarded check established that no original admission or charge
    /// remains. Removing this attachment closes the current account and
    /// returns the unused supply for windows that never opened.
    pub(crate) fn detach_fund(
        &mut self,
        processor: ProcessorId,
        id: FundId,
    ) -> Result<&'static mut [PeriodRecord], Error> {
        self.check_fund_detach(processor, id)?;
        let participant = self.participants[id.participant.slot]
            .take()
            .expect("original Fund");
        Ok(participant
            .fund
            .expect("funded participation")
            .periods
            .into_records())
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
    ) -> Result<Option<(DispatchCandidate, PeriodKey)>, Error> {
        let queue = Queue::Funded(fund);
        let Some(candidate) = self.nominate_for(processor, queue)? else {
            return Ok(None);
        };
        let reservation = self.periods(candidate.participation()).reserve(ceiling)?;
        Ok(Some((candidate, reservation.key())))
    }

    pub(crate) fn occupy_funded(
        &mut self,
        fund: FundId,
        candidate: DispatchCandidate,
        expected: PeriodKey,
        ceiling: Duration,
    ) -> Result<Occupancy, Error> {
        let queue = Queue::Funded(fund);
        let index = self.available(candidate.processor(), queue)?;
        let periods = self.periods(index);
        if periods.key()? != expected {
            return Err(Error::Gone);
        }
        let reservation = periods.reserve(ceiling)?;
        let occupancy = self.occupy_nomination(candidate, queue, true)?;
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
            (Departure::Interrupted | Departure::Unused, Some(LeaveDestination::Ready)) => {
                self.request_leave(occupancy, LeaveDestination::Ready)?;
            }
            (Departure::Returned, Some(LeaveDestination::Release)) => {
                self.request_leave(occupancy, LeaveDestination::Release)?;
            }
            (
                Departure::Deadline,
                Some(destination @ (LeaveDestination::Ready | LeaveDestination::Wait(_))),
            ) => {
                self.request_leave(occupancy, destination)?;
            }
            (Departure::Deadline, None) => {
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
        if let Some(entry) = &mut self.units[slot] {
            match departure {
                Departure::Interrupted => entry.funded_stack = FundedStack::Interrupted,
                Departure::Deadline => entry.funded_stack = FundedStack::Deadline,
                Departure::Unused => {}
                Departure::Returned => unreachable!("returned funded admission released"),
            }
        }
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
