//! One original prepared and measured occupancy, retaining its timing qualification.

use super::{LocalTiming, MeterReceipt, Sample, receipt::Evidence};

#[must_use]
pub(crate) struct PreparedMeter<'clock, Occupancy> {
    timing: LocalTiming<'clock>,
    occupancy: Occupancy,
}

#[must_use]
pub(crate) struct Meter<'clock, Occupancy> {
    prepared: PreparedMeter<'clock, Occupancy>,
    start: Sample<'clock>,
}

impl<'clock, Occupancy: Copy> PreparedMeter<'clock, Occupancy> {
    pub(crate) fn new(timing: &LocalTiming<'clock>, occupancy: Occupancy) -> Self {
        Self {
            timing: timing.measurement(),
            occupancy,
        }
    }

    pub(crate) fn occupancy(&self) -> Occupancy {
        self.occupancy
    }

    /// Retain the original preparation when the opening observation fails.
    pub(crate) fn start(self, sample: Sample<'clock>) -> Result<Meter<'clock, Occupancy>, Self> {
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

impl<'clock, Occupancy: Copy> Meter<'clock, Occupancy> {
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
