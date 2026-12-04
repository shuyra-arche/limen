//! Elapsed charge evidence produced by the original occupancy meter.

use super::DurationBounds;

#[must_use]
pub(crate) struct MeterReceipt<Occupancy> {
    pub(super) occupancy: Occupancy,
    pub(super) evidence: Evidence,
}

pub(super) enum Evidence {
    Unused,
    Measured(DurationBounds),
    Uncertain,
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
