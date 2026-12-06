//! Original funded participant and its logical Charge / Period transitions.

use core::time::Duration;

use super::{
    Class, DispatchCandidate, Error, FundId, Gate, LeaveDestination, LeaveRequest, Occupancy,
    ParticipationId, Placement, Room, RoomState,
    participation::{Participant, ParticipationClass},
    ready::ReadyList,
};
use crate::{
    basis::sign::SignId,
    metal::{
        chrono::treaty::DurationBounds,
        processor::treaty::{DispatchSet, ProcessorId},
    },
};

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
    admission: Gate,
    admissions: usize,
    pub(super) ready: ReadyList,
}

impl Fund {
    pub(super) fn identity(&self) -> FundId {
        self.periods.identity()
    }

    pub(super) fn admit(&mut self) {
        self.admissions = self
            .admissions
            .checked_add(1)
            .expect("bounded admission supply");
    }

    pub(super) fn release_admission(&mut self) {
        self.admissions = self
            .admissions
            .checked_sub(1)
            .expect("original funded admission");
    }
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
        debug_assert_eq!(self.attachment_position(processor), Ok(fund.participant));
        let periods = Periods::new(fund, schedule.quota, records);
        let material = Fund {
            schedule,
            sign,
            periods,
            admission: Gate::Open,
            admissions: 0,
            ready: ReadyList::new(),
        };
        let participant = Participant::new(
            processor,
            fund.participant.round,
            ParticipationClass::Funded(material),
        );
        self.install_participant(fund.participant, participant);
    }

    /// Derive the class from the real funded participant and its original
    /// Period identity, including after the final window is closed.
    pub(super) fn fund_for(&self, id: FundId) -> Result<&Fund, Error> {
        self.participants
            .original(id.participant)?
            .fund()
            .filter(|fund| fund.identity() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn fund_for_mut(&mut self, id: FundId) -> Result<&mut Fund, Error> {
        self.participants
            .original_mut(id.participant)?
            .fund_mut()
            .filter(|fund| fund.identity() == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn fund(&self, processor: ProcessorId, id: FundId) -> Result<&Fund, Error> {
        let participant = self.participants.original(id.participant)?;
        if participant.processor != processor {
            return Err(Error::Gone);
        }
        participant
            .fund()
            .filter(|fund| fund.identity() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn check_funded_admission(&self, id: FundId) -> Result<(), Error> {
        let fund = self.fund_for(id)?;
        if fund.admission != Gate::Open || fund.periods.exhausted() {
            return Err(Error::State);
        }
        Ok(())
    }

    pub(crate) fn begin_fund_detach(&mut self, id: FundId) -> Result<(), Error> {
        // Close new admissions, not the existing execution participation.
        self.fund_for_mut(id)?.admission = Gate::Shutting;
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
        if fund.admission == Gate::Open || fund.periods.has_charge() {
            return Err(Error::Busy);
        }
        let slot = self.check_ready_after(original)?;
        self.admissions.entries[slot]
            .as_ref()
            .expect("exact Ready")
            .funded_stack(id)
    }

    pub(crate) fn check_fund_detach(
        &self,
        processor: ProcessorId,
        id: FundId,
    ) -> Result<(), Error> {
        let fund = self.fund(processor, id)?;
        if fund.admission == Gate::Open
            || fund.periods.has_charge()
            || fund.admissions != 0
            || self
                .participants
                .original(id.participant)?
                .occupied
                .is_some()
        {
            return Err(Error::Busy);
        }
        assert!(fund.ready.is_empty(), "no remaining funded admission");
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
        let participant = self.participants.entries[id.participant.slot]
            .take()
            .expect("original Fund");
        Ok(participant
            .into_fund()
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
        let index = self.available(processor, Class::Funded(fund))?;
        self.periods(index).key()
    }

    pub(crate) fn closed_period(
        &self,
        processor: ProcessorId,
        fund: FundId,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        self.fund(processor, fund)?;
        let index = self.available(processor, Class::Funded(fund))?;
        self.periods(index).closed(key)
    }

    pub(crate) fn advance_period(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        expected: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let index = self.available(processor, Class::Funded(fund))?;
        self.periods_mut(index).advance(expected)
    }

    pub(crate) fn funded_candidate(
        &self,
        processor: ProcessorId,
        fund: FundId,
        ceiling: Duration,
    ) -> Result<Option<(DispatchCandidate, PeriodKey)>, Error> {
        let class = Class::Funded(fund);
        let Some(candidate) = self.nominate_for(processor, class)? else {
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
        let class = Class::Funded(fund);
        let index = self.available(candidate.processor(), class)?;
        let periods = self.periods(index);
        if periods.key()? != expected {
            return Err(Error::Gone);
        }
        let reservation = periods.reserve(ceiling)?;
        let occupancy = self.occupy_nomination(candidate, class, true)?;
        self.periods_mut(index).charge(occupancy, reservation);
        Ok(occupancy)
    }

    // Validate the original Fund before looking at either machine receipt.
    fn funded_departure(&self, fund: FundId, occupancy: Occupancy) -> Result<usize, Error> {
        self.check_funded(fund, occupancy)?;
        self.active(occupancy)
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
                let entry = self.admissions.entries[slot]
                    .as_ref()
                    .expect("occupied Unit");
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
        let id = self.periods(index).identity();
        self.commit_leave(occupancy)
            .expect("exact funded departure");
        self.periods_mut(index).settle(settlement);
        if let Some(entry) = &mut self.admissions.entries[slot] {
            match departure {
                Departure::Interrupted => entry.set_funded_stack(id, FundedStack::Interrupted),
                Departure::Deadline => entry.set_funded_stack(id, FundedStack::Deadline),
                Departure::Unused => {}
                Departure::Returned => unreachable!("returned funded admission released"),
            }
        }
        Ok(settlement)
    }

    fn periods(&self, id: ParticipationId) -> &Periods {
        self.participants.entries[id.slot]
            .as_ref()
            .filter(|p| p.round == id.round)
            .and_then(|p| p.fund().map(|fund| &fund.periods))
            .expect("funded participant")
    }

    fn periods_mut(&mut self, id: ParticipationId) -> &mut Periods {
        self.participants.entries[id.slot]
            .as_mut()
            .filter(|p| p.round == id.round)
            .and_then(|p| p.fund_mut().map(|fund| &mut fund.periods))
            .expect("funded participant")
    }
}

impl Room {
    /// Observe the current window of the original idle funded participant.
    pub fn funded_period(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
        fund: FundId,
    ) -> Result<PeriodKey, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|state| state.funded_period(processor, fund))
            .map_err(Error::Acquire)?
    }

    /// Read the immutable settlement of a closed original window.
    pub fn closed_funded_period(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
        fund: FundId,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let processor = self.local_dispatcher(dispatchers)?;
        self.state
            .acquire(|state| state.closed_period(processor, fund, key))
            .map_err(Error::Acquire)?
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/room/fund.rs"]
mod tests;
