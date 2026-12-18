//! Original funded participant and its logical Charge / Period transitions.

use core::time::Duration;

use super::{
    Class, DispatchCandidate, Error, FundId, Gate, Occupancy, Room, RoomState,
    participation::{Participant, ParticipationClass},
};
use {
    crate::{
        basis::{nest::LinkId, sign::SignId},
        utils::{identity::treaty::Slot, index::list::Fifo},
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{DispatchSet, ProcessorId},
    },
};

mod period;
mod schedule;
mod settlement;
pub use period::{ChargeSettlement, PeriodKey, PeriodSettlement};
pub(crate) use schedule::Schedule;
pub(crate) use settlement::FundedDeparture;

pub(crate) struct Fund {
    pub(crate) schedule: Schedule<'static>,
    pub(crate) sign: SignId,
    pub(crate) link: Option<LinkId>,
    records: &'static mut [Option<PeriodSettlement>],
    // The last open window and an exhausted schedule both have a full slice.
    current: usize,
    admission: Gate,
    admissions: usize,
    pub(super) ready: Fifo<Slot>,
}

impl Fund {
    pub(super) fn identity(&self) -> FundId {
        self.records[0]
            .as_ref()
            .expect("original first Period")
            .period
            .fund()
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

impl super::ParticipantStore {
    pub(super) fn fund_for(&self, id: FundId) -> Result<&Fund, Error> {
        self.original(id.participant)?
            .fund()
            .filter(|fund| fund.identity() == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn fund_for_mut(&mut self, id: FundId) -> Result<&mut Fund, Error> {
        self.original_mut(id.participant)?
            .fund_mut()
            .filter(|fund| fund.identity() == id)
            .ok_or(Error::Gone)
    }
}

impl RoomState {
    pub(crate) fn attach_fund(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        schedule: Schedule<'static>,
        sign: SignId,
        records: &'static mut [Option<PeriodSettlement>],
    ) {
        self.attach_fund_in(processor, fund, schedule, sign, records, None);
    }

    pub(crate) fn attach_fund_in(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        schedule: Schedule<'static>,
        sign: SignId,
        records: &'static mut [Option<PeriodSettlement>],
        link: Option<LinkId>,
    ) {
        debug_assert_eq!(self.attachment_position(processor), Ok(fund.participant));
        records[0] = Some(PeriodSettlement::first(fund, schedule.quota));
        let material = Fund {
            schedule,
            sign,
            link,
            records,
            current: 0,
            admission: Gate::Opened,
            admissions: 0,
            ready: Fifo::new(),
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
        let fund = self.participants.fund_for(id)?;
        if fund.admission != Gate::Opened || fund.exhausted() {
            return Err(Error::State);
        }
        Ok(())
    }

    pub(crate) fn begin_fund_detach(&mut self, id: FundId) -> Result<(), Error> {
        // Close new admissions, not the existing execution participation.
        self.participants.fund_for_mut(id)?.admission = Gate::Closed;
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
        if fund.admission == Gate::Opened
            || self
                .participants
                .original(id.participant)?
                .occupied
                .is_some()
        {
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
    ) -> Result<&'static mut [Option<PeriodSettlement>], Error> {
        self.check_fund_detach(processor, id)?;
        let participant = self.participants.remove(id.participant);
        Ok(participant
            .into_fund()
            .expect("funded participation")
            .records)
    }

    pub(crate) fn check_funded(&self, id: FundId, occupancy: Occupancy) -> Result<(), Error> {
        self.funded_departure(id, occupancy).map(|_| ())
    }

    pub(crate) fn funded_period(
        &self,
        processor: ProcessorId,
        fund: FundId,
    ) -> Result<PeriodKey, Error> {
        let original = self.fund(processor, fund)?;
        self.available(processor, Class::Funded(fund))?;
        Ok(original.current_period()?.period)
    }

    pub(crate) fn closed_period(
        &self,
        processor: ProcessorId,
        fund: FundId,
        key: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let original = self.fund(processor, fund)?;
        self.available(processor, Class::Funded(fund))?;
        original.closed_period(key)
    }

    pub(crate) fn advance_period(
        &mut self,
        processor: ProcessorId,
        fund: FundId,
        expected: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        self.available(processor, Class::Funded(fund))?;
        self.participants
            .fund_for_mut(fund)?
            .advance_period(expected)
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
        let account = original.current_period()?;
        account.remaining_after(ceiling)?;
        let period = account.period;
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
        let id = candidate.period.fund();
        let class = Class::Funded(id);
        self.available(candidate.ready.processor(), class)?;
        let fund = self.participants.fund_for(id)?;
        let account = fund.current_period()?;
        if account.period != candidate.period {
            return Err(Error::Gone);
        }
        // The checked window belongs to the original immutable schedule.
        debug_assert_eq!(candidate.ceiling, fund.schedule.ceiling);
        let remaining = account.remaining_after(fund.schedule.ceiling)?;
        let occupancy = self.occupy_nomination(candidate.ready, class, true)?;
        self.participants
            .fund_for_mut(id)
            .expect("occupied original Fund")
            .current_period_mut()
            .free = remaining;
        Ok(occupancy)
    }

    // The exact two-sided occupancy is the outstanding Charge. A matching
    // local slot, processor, or Period alone is insufficient.
    fn funded_departure(&self, id: FundId, occupancy: Occupancy) -> Result<(Slot, &Fund), Error> {
        let slot = self.active(occupancy)?;
        let fund = self.fund(occupancy.processor, id)?;
        if id.participant != occupancy.participation {
            return Err(Error::Gone);
        }
        Ok((slot, fund))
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
