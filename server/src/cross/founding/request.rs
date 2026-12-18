//! Prepaid request history. All material stays in the slot between operations.

use core::{num::NonZeroU64, ptr};

use super::{Creation, Error, Request, materials::Materials};
use crate::{
    basis::{
        cage::{CageId, CageOwner, CageTarget, Published},
        unit::{UnitCustody, UnitId, founding::UnitPublication},
    },
    utils::sync::treaty::TurnLock,
};

/// Historical identities from one completed creation. The supplying request
/// slot separately receives the sole Fresh Cage owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreateReceipt {
    pub unit: UnitId,
    pub fresh_cage: Option<CageId>,
}

pub(super) enum Stage {
    Prepared {
        worker: NonZeroU64,
        materials: Materials,
    },
    Published(CreateReceipt),
    Cancelled,
}

pub(super) struct Record {
    generation: Option<NonZeroU64>,
    pub accepted: Option<Accepted>,
    fresh_owner: Option<(NonZeroU64, CageOwner)>,
    object: Option<(NonZeroU64, UnitPublication)>,
}

/// An accepted request keeps its original inputs through publication or
/// cancellation. Only acknowledgment releases that history. Transitions move
/// the smaller stage, leaving the original request in its resident slot.
pub(super) struct Accepted {
    pub request: Request,
    pub stage: Stage,
}

impl Record {
    /// Commit the history and the supplier's one-time handoff under the same Turn.
    pub(super) fn publish(
        &mut self,
        unit: UnitId,
        owner: Option<CageOwner>,
        object: Option<UnitPublication>,
    ) -> CreateReceipt {
        let receipt = CreateReceipt {
            unit,
            fresh_cage: owner.as_ref().map(|owner| owner.reference().id()),
        };
        if let Some(owner) = owner {
            debug_assert!(self.fresh_owner.is_none());
            self.fresh_owner = Some((self.generation.expect("accepted request"), owner));
        }
        if let Some(object) = object {
            debug_assert!(self.object.is_none());
            self.object = Some((self.generation.expect("accepted request"), object));
        }
        self.accepted.as_mut().expect("accepted request").stage = Stage::Published(receipt);
        receipt
    }
}

/// Supply one resident slot per simultaneous creation or unacknowledged
/// result. The constructor holds the slot and appoints its recovery owner.
pub struct CreateSlot(pub(super) TurnLock<Record>);

impl CreateSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(Record {
            generation: Some(NonZeroU64::MIN),
            accepted: None,
            fresh_owner: None,
            object: None,
        }))
    }

    /// Take the original management qualification once. The request key
    /// identifies its generation, and the supplier presents the receiving
    /// slot. Acknowledging the history does not discard this handoff.
    pub fn take_fresh_cage(&self, key: CreateKey) -> Result<Option<CageOwner>, Error> {
        self.take(key, |record| &mut record.fresh_owner, |_| true)
    }

    /// Collect the original request's ordinary publication management.
    pub fn take_unit_object(
        &self,
        key: CreateKey,
    ) -> Result<Option<Published<UnitCustody>>, Error> {
        self.take_publication(key, None)
    }

    /// A separately appointed STOP supervisor presents its original private Cage.
    pub fn take_supervised_unit_object(
        &self,
        key: CreateKey,
        owner: &CageOwner,
    ) -> Result<Option<Published<UnitCustody>>, Error> {
        self.take_publication(key, Some(owner))
    }

    fn take_publication(
        &self,
        key: CreateKey,
        manager: Option<&CageOwner>,
    ) -> Result<Option<Published<UnitCustody>>, Error> {
        Ok(self
            .take(
                key,
                |record| &mut record.object,
                |publication| publication.collectible(manager),
            )?
            .map(|publication| publication.object))
    }

    fn take<T>(
        &self,
        key: CreateKey,
        position: impl FnOnce(&mut Record) -> &mut Option<(NonZeroU64, T)>,
        authorized: impl FnOnce(&T) -> bool,
    ) -> Result<Option<T>, Error> {
        if !ptr::eq(self, key.slot) {
            return Err(Error::Gone);
        }
        Ok(self.0.acquire(|record| {
            let handoff = position(record);
            if handoff.as_ref().is_some_and(|(generation, value)| {
                *generation == key.generation && authorized(value)
            }) {
                handoff.take().map(|(_, value)| value)
            } else {
                None
            }
        })?)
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
    /// A reserved Unit consumes this round even when the remaining preparation
    /// fails. In that case Materials has already returned every reservation.
    #[inline(never)]
    pub(super) fn accept(
        self,
        record: &mut Record,
        request: &Request,
        materials: Result<Materials, Error>,
    ) -> Result<Creation, Error> {
        assert_eq!(record.generation, Some(self.generation));
        assert!(record.accepted.is_none());
        let (stage, result) = match materials {
            Ok(materials) => {
                let worker = NonZeroU64::MIN;
                (
                    Stage::Prepared { worker, materials },
                    Ok(Creation::Prepared(PreparedUnit { key: self, worker })),
                )
            }
            Err(error) => (Stage::Cancelled, Err(error)),
        };
        record.accepted = Some(Accepted {
            request: *request,
            stage,
        });
        result
    }

    pub(super) fn check(self, record: &Record) -> Result<(), Error> {
        (record.generation == Some(self.generation))
            .then_some(())
            .ok_or(Error::Gone)
    }

    pub fn recall(self) -> Result<CreateStatus, Error> {
        self.slot.0.acquire(|record| {
            self.check(record)?;
            let Some(accepted) = &record.accepted else {
                return Ok(CreateStatus::Vacant);
            };
            Ok(match &accepted.stage {
                Stage::Prepared { .. } => CreateStatus::InProgress,
                Stage::Published(receipt) => CreateStatus::Published(*receipt),
                Stage::Cancelled => CreateStatus::Cancelled,
            })
        })?
    }

    /// Replace the exclusive processing credential. All previous processing
    /// uses recheck their round while holding this same slot at final commit.
    pub fn take_over(self) -> Result<PreparedUnit, Error> {
        self.slot.0.acquire(|record| {
            self.check(record)?;
            let Some(Accepted {
                stage: Stage::Prepared { worker, .. },
                ..
            }) = &mut record.accepted
            else {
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
            if !matches!(
                record.accepted.as_ref().map(|accepted| &accepted.stage),
                Some(Stage::Published(..) | Stage::Cancelled)
            ) {
                return Err(Error::State);
            }
            record.accepted = None;
            record.generation = self.generation.checked_add(1);
            Ok(())
        })?
    }

    pub(super) fn existing(
        self,
        record: &Record,
        request: &Request,
    ) -> Result<Option<Creation>, Error> {
        self.check(record)?;
        let Some(accepted) = &record.accepted else {
            if matches!(request.cage, Some(CageTarget::Fresh(_))) && record.fresh_owner.is_some() {
                return Err(Error::Capacity);
            }
            if request.issues.is_some() && record.object.is_some() {
                return Err(Error::Capacity);
            }
            return Ok(None);
        };
        if !accepted.request.matches(request) {
            return Err(Error::State);
        }
        let outcome = match &accepted.stage {
            Stage::Prepared { .. } => Ok(Creation::InProgress),
            Stage::Published(receipt) => Ok(Creation::Published(*receipt)),
            Stage::Cancelled => Err(Error::Gone),
        };
        outcome.map(Some)
    }
}

/// The sole processing credential. Dropping it does not abandon the reserved
/// resources. The constructor's retained key permits takeover or cancellation.
#[must_use]
pub struct PreparedUnit {
    pub(super) key: CreateKey,
    worker: NonZeroU64,
}

impl PreparedUnit {
    pub(super) fn original<'a>(&self, record: &'a Record) -> Result<(&'a Request, UnitId), Error> {
        self.key.check(record)?;
        match &record.accepted {
            Some(Accepted {
                request,
                stage: Stage::Prepared { worker, materials },
            }) if *worker == self.worker => Ok((request, materials.unit.id())),
            _ => Err(Error::Gone),
        }
    }
}
