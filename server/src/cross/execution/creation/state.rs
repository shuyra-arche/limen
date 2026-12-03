//! Prepaid request history. All material stays in the slot between operations.

use core::{num::NonZeroU64, ptr};

use super::{CreateInput, Creation, Error, PreparedCage, PreparedExecution, UnitReservation};
use crate::{
    basis::{cage::CageOwner, unit::UnitId},
    metal::sync::treaty::TurnLock,
};

/// Result of the original publication, retained independently of the child's
/// subsequent execution, End or reap. Only a Fresh request returns a Cage owner.
pub struct CreateReceipt {
    pub unit: UnitId,
    pub fresh_cage: Option<CageOwner>,
}

impl CreateReceipt {
    pub(super) fn repeat(&self) -> Self {
        Self {
            unit: self.unit,
            fresh_cage: self.fresh_cage.as_ref().map(CageOwner::duplicate),
        }
    }
}

pub(super) struct Materials {
    pub unit: UnitReservation,
    pub cage: Option<PreparedCage>,
    pub memory: Option<PreparedExecution>,
}

pub(super) enum Stage {
    Vacant,
    Prepared {
        request: CreateInput,
        worker: NonZeroU64,
        materials: Materials,
    },
    Published(CreateInput, CreateReceipt),
    Cancelled(CreateInput),
}

pub(super) struct Record {
    pub generation: Option<NonZeroU64>,
    pub stage: Stage,
}

/// Supply one resident slot per simultaneous creation or unacknowledged
/// result. The constructor holds the slot and appoints its recovery owner.
pub struct CreateSlot(pub(super) TurnLock<Record>);

impl CreateSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(Record {
            generation: Some(NonZeroU64::MIN),
            stage: Stage::Vacant,
        }))
    }

    /// Name the current request round, including any retained result.
    pub fn key(&'static self) -> Result<CreateKey, Error> {
        self.0.acquire(|record| {
            Ok(CreateKey {
                slot: self,
                generation: record.generation.ok_or(Error::IdentityExhausted)?,
            })
        })?
    }
}

impl Default for CreateSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// Copyable authority to inspect and recover this exact trusted constructor
/// request. It does not authorize work in a later round of the same slot.
#[derive(Clone, Copy)]
pub struct CreateKey {
    pub(super) slot: &'static CreateSlot,
    generation: NonZeroU64,
}

impl PartialEq for CreateKey {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.slot, other.slot) && self.generation == other.generation
    }
}
impl Eq for CreateKey {}

pub enum CreateStatus {
    Vacant,
    InProgress,
    Published(CreateReceipt),
    Cancelled,
}

impl CreateKey {
    pub(super) fn check(self, record: &Record) -> Result<(), Error> {
        (record.generation == Some(self.generation))
            .then_some(())
            .ok_or(Error::Gone)
    }

    pub fn recall(self) -> Result<CreateStatus, Error> {
        self.slot.0.acquire(|record| {
            self.check(record)?;
            Ok(match &record.stage {
                Stage::Vacant => CreateStatus::Vacant,
                Stage::Prepared { .. } => CreateStatus::InProgress,
                Stage::Published(_, receipt) => CreateStatus::Published(receipt.repeat()),
                Stage::Cancelled(_) => CreateStatus::Cancelled,
            })
        })?
    }

    /// Replace the exclusive processing credential. All previous processing
    /// uses recheck their round while holding this same slot at final commit.
    pub fn take_over(self) -> Result<PreparedUnit, Error> {
        self.slot.0.acquire(|record| {
            self.check(record)?;
            let Stage::Prepared { worker, .. } = &mut record.stage else {
                return Err(Error::State);
            };
            *worker = worker.checked_add(1).ok_or(Error::IdentityExhausted)?;
            Ok(PreparedUnit {
                key: self,
                worker: *worker,
            })
        })?
    }

    /// Retire only the historical creation result or cancellation tombstone.
    pub fn acknowledge(self) -> Result<(), Error> {
        self.slot.0.acquire(|record| {
            self.check(record)?;
            if !matches!(record.stage, Stage::Published(..) | Stage::Cancelled(_)) {
                return Err(Error::State);
            }
            record.stage = Stage::Vacant;
            record.generation = self.generation.checked_add(1);
            Ok(())
        })?
    }

    pub(super) fn existing(
        self,
        record: &Record,
        request: CreateInput,
    ) -> Result<Option<Creation>, Error> {
        self.check(record)?;
        let (original, outcome) = match &record.stage {
            Stage::Vacant => return Ok(None),
            Stage::Prepared { request, .. } => (request, Ok(Creation::InProgress)),
            Stage::Published(request, receipt) => {
                (request, Ok(Creation::Published(receipt.repeat())))
            }
            Stage::Cancelled(request) => (request, Err(Error::Gone)),
        };
        if !original.matches(request) {
            return Err(Error::State);
        }
        outcome.map(Some)
    }
}

/// The sole processing credential. Dropping it does not abandon the reserved
/// resources. The constructor's retained key permits takeover or cancellation.
#[must_use]
pub struct PreparedUnit {
    pub(super) key: CreateKey,
    pub(super) worker: NonZeroU64,
}

impl PreparedUnit {
    pub(super) fn request(&self, record: &Record) -> Result<CreateInput, Error> {
        self.key.check(record)?;
        match &record.stage {
            Stage::Prepared {
                request, worker, ..
            } if *worker == self.worker => Ok(*request),
            _ => Err(Error::Gone),
        }
    }
}
