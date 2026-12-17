//! Exact admission, participation, occupancy and Fund identities.

use super::Error;
use core::num::NonZeroU64;

use crate::utils::identity::treaty::Slot;

use {
    crate::basis::unit::{Scope as UnitScope, UnitId},
    metal::processor::treaty::ProcessorId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AdmissionId(pub(super) NonZeroU64);

impl AdmissionId {
    pub(in crate::basis) fn serial(self) -> NonZeroU64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ParticipationId {
    pub(super) slot: Slot,
    pub(super) round: NonZeroU64,
}

// This sequence is scoped by the admission in Occupancy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct OccupancyId(pub(super) NonZeroU64);

/// One dispatch of an admitted Unit on a participating processor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Occupancy {
    pub(super) id: OccupancyId,
    pub(super) unit: UnitId,
    pub(super) admission: AdmissionId,
    pub(super) processor: ProcessorId,
    pub(super) participation: ParticipationId,
}

impl Occupancy {
    pub(super) fn successor(self) -> Result<OccupancyId, Error> {
        self.id
            .0
            .checked_add(1)
            .map(OccupancyId)
            .ok_or(Error::IdentityExhausted)
    }

    pub(crate) fn has_successor(self) -> bool {
        self.successor().is_ok()
    }

    pub fn unit(self) -> UnitId {
        self.unit
    }

    pub fn admission(self) -> AdmissionId {
        self.admission
    }

    pub fn processor(self) -> usize {
        self.processor.get()
    }
}

/// Identifies one attachment, including its original Room and non-reused round.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Participation {
    pub(super) room: UnitScope,
    pub(super) id: ParticipationId,
}

impl Occupancy {
    pub fn participation(self) -> Participation {
        Participation {
            room: self.unit.scope(),
            id: self.participation,
        }
    }
}

/// The actual Room and its non-reused funded participation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FundId {
    pub(super) room: UnitScope,
    pub(super) participant: ParticipationId,
}
