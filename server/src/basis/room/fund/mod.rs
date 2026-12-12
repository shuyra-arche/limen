//! Original funded participant and its logical Charge / Period transitions.

use core::time::Duration;

use super::{
    Class, DispatchCandidate, Error, FundId, Gate, Occupancy, ParticipationId, Room, RoomState,
    admission::ready::ReadyList,
    participation::{Participant, ParticipationClass},
};
use {
    crate::{
        basis::{nest::LinkId, sign::SignId},
        utils::identity::treaty::Slot,
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{DispatchSet, ProcessorId},
    },
};

mod period;
mod schedule;
mod settlement;
use period::Periods;
pub use period::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};
pub(crate) use schedule::Schedule;
pub(crate) use settlement::FundedDeparture;

pub(crate) struct Fund {
    pub(crate) schedule: Schedule<'static>,
    pub(crate) sign: SignId,
    pub(crate) link: Option<LinkId>,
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

/// The Ready nomination and schedule observed together in the original Room.
/// Discovery charges nothing. Occupation must recheck the period, remaining
/// budget and FIFO head before publishing the Charge.
pub(crate) struct FundedCandidate {
    ready: DispatchCandidate,
    period: PeriodKey,
    ceiling: Duration,
    window: (Deadline<'static>, Deadline<'static>),
    closes: u64,
}

impl FundedCandidate {
    pub(crate) fn ready(&self) -> DispatchCandidate {
        self.ready
    }

    pub(crate) fn ceiling(&self) -> Duration {
        self.ceiling
    }

    pub(crate) fn window(&self) -> (Deadline<'static>, Deadline<'static>) {
        self.window
    }

    pub(crate) fn closes(&self) -> u64 {
        self.closes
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

impl RoomState {
    pub(crate) fn attach_fund(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        schedule: Schedule<'static>,
        sign: SignId,
        records: &'static mut [PeriodRecord],
    ) {
        self.attach_fund_in(processor, fund, schedule, sign, records, None);
    }

    pub(crate) fn attach_fund_in(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        schedule: Schedule<'static>,
        sign: SignId,
        records: &'static mut [PeriodRecord],
        link: Option<LinkId>,
    ) {
        debug_assert_eq!(self.attachment_position(processor), Ok(fund.participant));
        let periods = Periods::new(fund, schedule.quota, records);
        let material = Fund {
            schedule,
            sign,
            link,
            periods,
            admission: Gate::Opened,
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

    pub(crate) fn check_funded_admission(&self, id: FundId) -> Result<(), Error> {
        let fund = self.fund_for(id)?;
        if fund.admission != Gate::Opened || fund.periods.exhausted() {
            return Err(Error::State);
        }
        Ok(())
    }

    pub(crate) fn begin_fund_detach(&mut self, id: FundId) -> Result<(), Error> {
        // Close new admissions, not the existing execution participation.
        self.fund_for_mut(id)?.admission = Gate::Closed;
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
        if fund.admission == Gate::Opened || fund.periods.has_charge() {
            return Err(Error::Busy);
        }
        let slot = self.check_ready_after(original)?;
        self.admissions.get(slot).funded_stack(id)
    }

    pub(crate) fn check_fund_detach(
        &self,
        processor: ProcessorId,
        id: FundId,
    ) -> Result<(), Error> {
        let fund = self.fund(processor, id)?;
        if fund.admission == Gate::Opened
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
        let participant = self.participants.remove(id.participant);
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
    ) -> Result<Option<FundedCandidate>, Error> {
        let original = self.fund(processor, fund)?;
        let Some(ready) = self.nominate_for(processor, Class::Funded(fund))? else {
            return Ok(None);
        };
        let schedule = &original.schedule;
        let ceiling = schedule.ceiling;
        let period = original.periods.reserve(ceiling)?.key();
        let window = schedule.window(fund, period).ok_or(Error::Gone)?;
        Ok(Some(FundedCandidate {
            ready,
            period,
            ceiling,
            window,
            closes: schedule.closes(),
        }))
    }

    pub(crate) fn occupy_funded(
        &mut self,
        candidate: &FundedCandidate,
    ) -> Result<Occupancy, Error> {
        let class = Class::Funded(candidate.period.fund());
        let index = self.available(candidate.ready.processor(), class)?;
        let periods = self.periods(index);
        if periods.key()? != candidate.period {
            return Err(Error::Gone);
        }
        let reservation = periods.reserve(candidate.ceiling)?;
        let occupancy = self.occupy_nomination(candidate.ready, class, true)?;
        self.periods_mut(index).charge(occupancy, reservation);
        Ok(occupancy)
    }

    // Validate the original Fund before looking at either machine receipt.
    fn funded_departure(&self, fund: FundId, occupancy: Occupancy) -> Result<Slot, Error> {
        self.check_funded(fund, occupancy)?;
        self.active(occupancy)
    }

    fn periods(&self, id: ParticipationId) -> &Periods {
        self.participants
            .original(id)
            .expect("funded participant")
            .fund()
            .map(|fund| &fund.periods)
            .expect("funded participant")
    }

    fn periods_mut(&mut self, id: ParticipationId) -> &mut Periods {
        self.participants
            .original_mut(id)
            .expect("funded participant")
            .fund_mut()
            .map(|fund| &mut fund.periods)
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
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(
                metal::processor::treaty::DispatchError::Context,
            ));
        }
        let processor = dispatchers
            .resident_processor()
            .map_err(Error::Dispatcher)?;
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
        if self.dispatchers != dispatchers.identity() {
            return Err(Error::Dispatcher(
                metal::processor::treaty::DispatchError::Context,
            ));
        }
        let processor = dispatchers
            .resident_processor()
            .map_err(Error::Dispatcher)?;
        self.state
            .acquire(|state| state.closed_period(processor, fund, key))
            .map_err(Error::Acquire)?
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/room/fund.rs"]
mod tests;
