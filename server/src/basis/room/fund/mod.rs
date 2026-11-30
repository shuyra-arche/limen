//! Joint Room admission and departure for the original funded participant.

use core::{num::NonZeroUsize, time::Duration};

use super::{
    Error, LeaveDestination, LeaveRequest, Occupancy, Participant, ParticipationId, Placement,
    Queue, Room, RoomState, UnitId, UnitScope,
};
use crate::basis::sign::SignId;
use crate::metal::{
    chrono::treaty::{Clock, Deadline, LocalTiming, MeterReceipt},
    processor::treaty::{DispatchSet, LeaveReceipt, ProcessorId},
};

mod period;
use period::Periods;
pub use period::{ChargeSettlement, PeriodKey, PeriodRecord, PeriodSettlement};

/// The actual Room and its non-reused funded participation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FundId {
    room: UnitScope,
    participant: ParticipationId,
}

pub(crate) struct Fund {
    pub(crate) schedule: Schedule<'static>,
    pub(crate) sign: SignId,
    periods: Periods,
}

impl Room {
    pub(crate) fn fund_identity(&self, participant: ParticipationId) -> FundId {
        FundId {
            room: self.unit_scope,
            participant,
        }
    }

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

/// The exact finite window supply admitted for one Room Fund.
pub(crate) struct Schedule<'clock> {
    clock: &'clock Clock,
    first: u64,
    width: u64,
    last: u64,
    windows: NonZeroUsize,
    pub(crate) quota: Duration,
    pub(crate) ceiling: Duration,
}

impl<'clock> Schedule<'clock> {
    pub(crate) fn new(
        timing: &LocalTiming<'clock>,
        opens: Deadline<'clock>,
        shuts: Deadline<'clock>,
        quota: Duration,
        ceiling: Duration,
        records: &[PeriodRecord],
    ) -> Option<Self> {
        if quota < ceiling
            || ceiling.is_zero()
            || !PeriodRecord::accepts(records)
            || !timing.window_valid(opens, shuts)
        {
            return None;
        }
        let clock = timing.clock();
        let windows = NonZeroUsize::new(records.len())?;
        let first = clock.count_for(opens)?;
        let width = clock.count_for(shuts)?.checked_sub(first)?;
        let last = first.checked_add(width.checked_mul(u64::try_from(windows.get()).ok()?)?)?;
        if last == u64::MAX || !timing.window_valid(opens, clock.deadline(last)) {
            return None;
        }
        Some(Self {
            clock,
            first,
            width,
            last,
            windows,
            quota,
            ceiling,
        })
    }

    pub(crate) fn closes(&self) -> u64 {
        self.last
    }

    pub(crate) fn window(
        &self,
        fund: FundId,
        key: PeriodKey,
    ) -> Option<(Deadline<'clock>, Deadline<'clock>)> {
        let window = key.window();
        if !key.belongs_to(fund) || window > self.windows {
            return None;
        }
        // Construction checked multiplication and addition for the last window.
        let shuts = self.first + self.width * u64::try_from(window.get()).ok()?;
        Some((
            self.clock.deadline(shuts - self.width),
            self.clock.deadline(shuts),
        ))
    }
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
        let slot = &mut self.participants[fund.participant.0];
        assert!(slot.is_none());
        let mut participant = Participant::new(processor);
        participant.queue = Queue::Funded(fund);
        let periods = Periods::new(fund, schedule.quota, records);
        participant.fund = Some(Fund {
            schedule,
            sign,
            periods,
        });
        *slot = Some(participant);
    }

    pub(crate) fn fund(&self, processor: ProcessorId, id: FundId) -> Result<&Fund, Error> {
        let slot = self
            .participants
            .get(id.participant.0)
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

    /// A new destination is supplied for a stop or terminal return.
    /// None consumes only an already published Wait and a cooperative Leave.
    pub(crate) fn settle_funded(
        &mut self,
        fund: FundId,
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
            .and_then(|p| p.fund.as_ref().map(|fund| &fund.periods))
            .expect("funded participant")
    }

    fn periods_mut(&mut self, id: super::ParticipationId) -> &mut Periods {
        self.participants[id.0]
            .as_mut()
            .and_then(|p| p.fund.as_mut().map(|fund| &mut fund.periods))
            .expect("funded participant")
    }
}
