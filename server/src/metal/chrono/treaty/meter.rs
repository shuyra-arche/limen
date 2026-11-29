//! One original prepared and measured occupancy, retaining its timing qualification.

use super::{DurationBounds, LocalTiming, Sample};

#[must_use]
pub(crate) struct PreparedMeter<'timing, 'clock, Occupancy> {
    timing: &'timing LocalTiming<'clock>,
    occupancy: Occupancy,
}

#[must_use]
pub(crate) struct Meter<'timing, 'clock, Occupancy> {
    prepared: PreparedMeter<'timing, 'clock, Occupancy>,
    start: Sample<'clock>,
}

#[must_use]
pub(crate) struct MeterReceipt<Occupancy> {
    occupancy: Occupancy,
    evidence: Evidence,
}

enum Evidence {
    Unused,
    Measured(DurationBounds),
    Uncertain,
}

impl<'timing, 'clock, Occupancy: Copy> PreparedMeter<'timing, 'clock, Occupancy> {
    pub(crate) fn new(timing: &'timing LocalTiming<'clock>, occupancy: Occupancy) -> Self {
        Self { timing, occupancy }
    }

    pub(crate) fn occupancy(&self) -> Occupancy {
        self.occupancy
    }

    /// Retain the original preparation when the opening observation fails.
    pub(crate) fn start(
        self,
        sample: Sample<'clock>,
    ) -> Result<Meter<'timing, 'clock, Occupancy>, Self> {
        if !self.timing.accepts(sample) {
            return Err(self);
        }
        Ok(Meter {
            prepared: self,
            start: sample,
        })
    }

    /// Cancel an unstarted preparation. The execution owner separately
    /// establishes the matching unused Leave before joint settlement.
    pub(crate) fn unused(self) -> MeterReceipt<Occupancy> {
        MeterReceipt {
            occupancy: self.occupancy,
            evidence: Evidence::Unused,
        }
    }
}

impl<'clock, Occupancy: Copy> Meter<'_, 'clock, Occupancy> {
    pub(crate) fn occupancy(&self) -> Occupancy {
        self.prepared.occupancy()
    }

    /// Closing consumes the unique start and uses its original qualification.
    /// Missing, foreign, reversed or expired observations are not zero time.
    pub(crate) fn close(self, sample: Option<Sample<'clock>>) -> MeterReceipt<Occupancy> {
        let evidence = sample
            .and_then(|end| self.prepared.timing.measure(self.start, end))
            .map_or(Evidence::Uncertain, Evidence::Measured);
        MeterReceipt {
            occupancy: self.prepared.occupancy,
            evidence,
        }
    }
}

impl<Occupancy: Copy> MeterReceipt<Occupancy> {
    pub(crate) fn is_unused(&self) -> bool {
        matches!(self.evidence, Evidence::Unused)
    }

    pub(crate) fn occupancy(&self) -> Occupancy {
        self.occupancy
    }

    /// Observation may be repeated for settlement retries, without copying
    /// or consuming the original retained receipt.
    pub(crate) fn evidence(&self) -> Option<DurationBounds> {
        match self.evidence {
            Evidence::Unused => Some(DurationBounds {
                minimum: core::time::Duration::ZERO,
                maximum: core::time::Duration::ZERO,
            }),
            Evidence::Measured(bounds) => Some(bounds),
            Evidence::Uncertain => None,
        }
    }
}
