//! The finite window supply in one original admitted clock domain.

use core::{num::NonZeroUsize, time::Duration};

use metal::chrono::treaty::{Clock, Deadline, LocalTiming};

use super::{FundId, PeriodKey, PeriodSettlement};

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
        records: &[Option<PeriodSettlement>],
    ) -> Option<Self> {
        if quota < ceiling
            || ceiling.is_zero()
            || records.iter().any(Option::is_some)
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
        if key.fund() != fund || window > self.windows {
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
