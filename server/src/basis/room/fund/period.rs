//! The original prepaid Charge and finite Period accounts; no native stop or receipt operations.

use core::{num::NonZeroUsize, time::Duration};

use super::super::{Error, Occupancy};
use super::FundId;
use crate::metal::chrono::treaty::DurationBounds;

#[derive(Clone, Copy)]
struct Charge {
    occupancy: Occupancy,
    ceiling: Duration,
}

/// One ordinary window in the original resident Fund. Its ordinal is never
/// reused in that Fund, even after its account has closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeriodKey {
    fund: FundId,
    window: NonZeroUsize,
}

impl PeriodKey {
    pub(super) fn belongs_to(self, fund: FundId) -> bool {
        self.fund == fund
    }

    pub const fn window(self) -> NonZeroUsize {
        self.window
    }
}

/// The final original account. Retained in its supplied record after advance.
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

struct Period {
    key: PeriodKey,
    quota: Duration,
    free: Duration,
    spent: Duration,
    excess: Duration,
    charge: Option<Charge>,
}

impl Period {
    fn new(key: PeriodKey, quota: Duration) -> Self {
        Self {
            key,
            quota,
            free: quota,
            spent: Duration::ZERO,
            excess: Duration::ZERO,
            charge: None,
        }
    }

    fn reserve(&self, ceiling: Duration) -> Result<Duration, Error> {
        if self.charge.is_some() {
            return Err(Error::Busy);
        }
        if self.excess != Duration::ZERO {
            return Err(Error::Budget);
        }
        self.free.checked_sub(ceiling).ok_or(Error::Budget)
    }

    fn settlement(
        &self,
        occupancy: Occupancy,
        evidence: DurationBounds,
    ) -> Result<ChargeSettlement, Error> {
        let charge = self
            .charge
            .filter(|charge| charge.occupancy == occupancy)
            .ok_or(Error::Gone)?;
        if evidence.minimum > evidence.maximum {
            return Err(Error::Timing);
        }
        let billed = evidence.maximum;
        let refund = charge.ceiling.saturating_sub(billed);
        let overspend = billed.saturating_sub(charge.ceiling);
        Ok(ChargeSettlement {
            period: self.key,
            occupancy,
            evidence,
            spent: self.spent.checked_add(billed).ok_or(Error::Capacity)?,
            free: self.free.checked_add(refund).ok_or(Error::Capacity)?,
            excess: self.excess.checked_add(overspend).ok_or(Error::Capacity)?,
        })
    }

    fn close(&self) -> Result<PeriodSettlement, Error> {
        if self.charge.is_some() {
            return Err(Error::Busy);
        }
        Ok(PeriodSettlement {
            period: self.key,
            quota: self.quota,
            spent: self.spent,
            free: self.free,
            excess: self.excess,
        })
    }

    fn settle(&mut self, result: ChargeSettlement) {
        debug_assert_eq!(self.key, result.period);
        self.free = result.free;
        self.spent = result.spent;
        self.excess = result.excess;
        self.charge = None;
    }
}

/// One supplied record per certified ordinary window. Old accounts remain
/// in their original slots and are never reused by another window.
pub struct PeriodRecord {
    period: Option<Period>,
}

impl PeriodRecord {
    pub const EMPTY: Self = Self { period: None };

    /// Read the final account from period storage returned by funded detach.
    pub fn settlement(&self) -> Option<PeriodSettlement> {
        self.period.as_ref()?.close().ok()
    }

    pub(in crate::basis) fn accepts(records: &[Self]) -> bool {
        !records.is_empty() && records.iter().all(|record| record.period.is_none())
    }
}

pub(in crate::basis::room) struct Periods {
    records: &'static mut [PeriodRecord],
    current: usize,
}

/// The checked debit, consumed under the same Room protection that
/// establishes the corresponding Occupancy.
pub(super) struct Reservation {
    key: PeriodKey,
    ceiling: Duration,
    free: Duration,
}

impl Reservation {
    pub(super) fn key(&self) -> PeriodKey {
        self.key
    }
}

impl Periods {
    /// The first accepted window retains the actual Fund identity throughout
    /// the lifetime of this material, including exhaustion.
    pub(super) fn identity(&self) -> FundId {
        self.records[0]
            .period
            .as_ref()
            .expect("original first Period")
            .key
            .fund
    }

    pub(super) fn key(&self) -> Result<PeriodKey, Error> {
        Ok(self.current()?.key)
    }

    pub(super) fn reserve(&self, ceiling: Duration) -> Result<Reservation, Error> {
        let period = self.current()?;
        Ok(Reservation {
            key: period.key,
            ceiling,
            free: period.reserve(ceiling)?,
        })
    }

    pub(super) fn charge(&mut self, occupancy: Occupancy, reservation: Reservation) {
        let period = self.current_mut();
        assert_eq!(period.key, reservation.key);
        assert_eq!(period.reserve(reservation.ceiling), Ok(reservation.free));
        period.free = reservation.free;
        period.charge = Some(Charge {
            occupancy,
            ceiling: reservation.ceiling,
        });
    }

    pub(super) fn settlement(
        &self,
        occupancy: Occupancy,
        evidence: DurationBounds,
    ) -> Result<ChargeSettlement, Error> {
        self.current()?.settlement(occupancy, evidence)
    }

    pub(super) fn settle(&mut self, settlement: ChargeSettlement) {
        self.current_mut().settle(settlement);
    }

    pub(super) fn new(fund: FundId, quota: Duration, records: &'static mut [PeriodRecord]) -> Self {
        let key = PeriodKey {
            fund,
            window: NonZeroUsize::MIN,
        };
        records[0].period = Some(Period::new(key, quota));
        Self {
            records,
            current: 0,
        }
    }

    pub(super) fn exhausted(&self) -> bool {
        self.current == self.records.len()
    }

    pub(super) fn has_charge(&self) -> bool {
        self.current().is_ok_and(|period| period.charge.is_some())
    }

    pub(super) fn into_records(self) -> &'static mut [PeriodRecord] {
        self.records
    }

    fn current(&self) -> Result<&Period, Error> {
        self.records
            .get(self.current)
            .and_then(|record| record.period.as_ref())
            .ok_or(Error::Gone)
    }

    fn current_mut(&mut self) -> &mut Period {
        self.records[self.current]
            .period
            .as_mut()
            .expect("current Period")
    }

    pub(super) fn closed(&self, key: PeriodKey) -> Result<PeriodSettlement, Error> {
        let index = key.window.get() - 1;
        if index >= self.current {
            return Err(Error::Gone);
        }
        let period = self.records[index].period.as_ref().ok_or(Error::Gone)?;
        if period.key != key {
            return Err(Error::Gone);
        }
        period.close()
    }

    pub(super) fn advance(&mut self, expected: PeriodKey) -> Result<PeriodSettlement, Error> {
        let period = self.current()?;
        if period.key != expected {
            return Err(Error::Gone);
        }
        let closed = period.close()?;
        let next = self.current.checked_add(1).ok_or(Error::Capacity)?;
        if next == self.records.len() {
            // The finite certified schedule has ended; retain the last account.
            self.current = next;
            return Ok(closed);
        }
        if closed.excess != Duration::ZERO {
            // A later window does not re-certify an invalid supply.
            return Err(Error::Budget);
        }
        let window = expected.window.checked_add(1).ok_or(Error::Capacity)?;
        let record = self.records.get_mut(next).ok_or(Error::Capacity)?;
        if record.period.is_some() {
            return Err(Error::State);
        }
        let key = PeriodKey {
            fund: expected.fund,
            window,
        };
        record.period = Some(Period::new(key, closed.quota));
        self.current = next;
        Ok(closed)
    }
}
