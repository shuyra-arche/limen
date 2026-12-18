//! The original prepaid Charge and finite Period accounts; no native stop or receipt operations.

use core::{num::NonZeroUsize, time::Duration};

use super::super::{Error, Occupancy};
use super::{Fund, FundId};
use metal::chrono::treaty::DurationBounds;

/// One ordinary window in the original resident Fund. Its ordinal is never
/// reused in that Fund, even after its account has closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeriodKey {
    fund: FundId,
    window: NonZeroUsize,
}

impl PeriodKey {
    pub(super) fn fund(self) -> FundId {
        self.fund
    }

    pub const fn window(self) -> NonZeroUsize {
        self.window
    }
}

/// One account per window. Room holds the entire slice exclusively until
/// detach. Only final balances are observable outside that loan. During a
/// funded Occupancy, free already excludes the original Schedule ceiling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeriodSettlement {
    pub period: PeriodKey,
    pub quota: Duration,
    pub spent: Duration,
    pub free: Duration,
    pub excess: Duration,
}

/// The closed original charge and the resulting balance of its own Period.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChargeSettlement {
    pub period: PeriodKey,
    pub occupancy: Occupancy,
    pub evidence: DurationBounds,
    pub spent: Duration,
    pub free: Duration,
    pub excess: Duration,
}

impl PeriodSettlement {
    pub(super) fn first(fund: FundId, quota: Duration) -> Self {
        Self::new(
            PeriodKey {
                fund,
                window: NonZeroUsize::MIN,
            },
            quota,
        )
    }

    fn new(period: PeriodKey, quota: Duration) -> Self {
        Self {
            period,
            quota,
            free: quota,
            spent: Duration::ZERO,
            excess: Duration::ZERO,
        }
    }

    pub(super) fn remaining_after(&self, ceiling: Duration) -> Result<Duration, Error> {
        if self.excess != Duration::ZERO {
            return Err(Error::Budget);
        }
        self.free.checked_sub(ceiling).ok_or(Error::Budget)
    }
}

impl Fund {
    /// Called after matching the original active pair in this Turn. Only
    /// occupy_funded can install that pair on a funded participant. Its
    /// one immutable Schedule fixes the debit, and an occupied participant
    /// cannot advance the window or detach. The Meter still proves the bill.
    pub(super) fn settlement(
        &self,
        occupancy: Occupancy,
        evidence: DurationBounds,
    ) -> Result<ChargeSettlement, Error> {
        let account = self.current_period()?;
        if evidence.minimum > evidence.maximum {
            return Err(Error::Timing);
        }
        let ceiling = self.schedule.ceiling;
        let billed = evidence.maximum;
        let refund = ceiling.saturating_sub(billed);
        let overspend = billed.saturating_sub(ceiling);
        Ok(ChargeSettlement {
            period: account.period,
            occupancy,
            evidence,
            spent: account.spent.checked_add(billed).ok_or(Error::Capacity)?,
            free: account.free.checked_add(refund).ok_or(Error::Capacity)?,
            excess: account
                .excess
                .checked_add(overspend)
                .ok_or(Error::Capacity)?,
        })
    }

    pub(super) fn exhausted(&self) -> bool {
        self.current == self.records.len()
    }

    pub(super) fn current_period(&self) -> Result<&PeriodSettlement, Error> {
        self.records
            .get(self.current)
            .and_then(Option::as_ref)
            .ok_or(Error::Gone)
    }

    pub(super) fn current_period_mut(&mut self) -> &mut PeriodSettlement {
        self.records[self.current].as_mut().expect("current Period")
    }

    pub(super) fn settle(&mut self, result: ChargeSettlement) {
        let account = self.current_period_mut();
        debug_assert_eq!(account.period, result.period);
        account.free = result.free;
        account.spent = result.spent;
        account.excess = result.excess;
    }

    pub(super) fn closed_period(&self, key: PeriodKey) -> Result<PeriodSettlement, Error> {
        let index = key.window.get() - 1;
        if index >= self.current {
            return Err(Error::Gone);
        }
        self.records[index]
            .filter(|account| account.period == key)
            .ok_or(Error::Gone)
    }

    /// Room has already checked that the original participation is available.
    pub(super) fn advance_period(
        &mut self,
        expected: PeriodKey,
    ) -> Result<PeriodSettlement, Error> {
        let closed = *self.current_period()?;
        if closed.period != expected {
            return Err(Error::Gone);
        }
        let next = self.current.checked_add(1).ok_or(Error::Capacity)?;
        if next == self.records.len() {
            self.current = next;
            return Ok(closed);
        }
        if closed.excess != Duration::ZERO {
            // A later window does not re-certify an invalid supply.
            return Err(Error::Budget);
        }
        let window = expected.window.checked_add(1).ok_or(Error::Capacity)?;
        let record = self.records.get_mut(next).ok_or(Error::Capacity)?;
        if record.is_some() {
            return Err(Error::State);
        }
        let key = PeriodKey {
            fund: expected.fund,
            window,
        };
        *record = Some(PeriodSettlement::new(key, closed.quota));
        self.current = next;
        Ok(closed)
    }
}
