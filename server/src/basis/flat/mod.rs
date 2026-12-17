//! Sparse logical slots of unique physical dispositions.

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{PageCount, PageSize},
};

use super::{
    cell::{self, Cell},
    pend::{self, HoldingAccess, Observe},
};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnScope, TurnWorkspace,
    },
};

mod authority;
mod construction;
pub use construction::{FlatObject, FlatObjectSlot};
mod care;
mod conversion;
pub mod data;
mod slot;
pub(crate) use care::PAIR_MAINTENANCE_TURNS;
mod result;
mod retirement;
pub(in crate::basis) mod snapshot;

pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{FlatIssuer, FlatPermit, FlatRight};
pub(crate) use care::maintenance_successor;
#[cfg(test)]
pub(crate) use care::while_copy_executing;
pub use care::{
    CareControl, CareCopy, CareOutcome, CareReceipt, CareReceiver, CareRequest, CareRequestId,
    CareRequestState, CareResult, CareSlice, CareZero, cancel_maintenance_offer,
};
#[cfg(test)]
pub(crate) use conversion::tests::{interleave_merge, interleave_split};
pub use conversion::{ConversionReceipt, ConversionSource, FlatConversion};
pub(crate) use data::BoundSource;
use data::Source;
pub use data::{
    ContentConfirmation, ContentConfirmationReceipt, ContentError, ContentEvidenceConsent,
    ContentEvidenceIssue, ContentEvidenceIssuer, ContentEvidenceOffer, ContentEvidencePermit,
    ContentEvidenceReceiver, ContentEvidenceRole, ContentHistoryCursor, ContentHistoryDiscovery,
    ContentStorage, Decision, Publication, RECOVERY_ROLE_COUNT, RecoverableConstruction,
    RecoverableObject, RecoveryConsent, RecoveryHolding, RecoveryIssue, RecoveryIssuer,
    RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryReference, RecoveryRole, Residence,
};
pub(super) use data::{EvidenceIssueSeal, FoundingSeal};
pub use data::{RecoveryWindow, ResidentPage};
pub use retirement::{
    DeleteReceipt, FlatDelete, FlatRetirement, FlatReturn, RecoveryDeleteReceiver,
    RetirementMaintenance, RetirementProgress,
};
use slot::SlotRecord;
pub use slot::index::SlotStorage;
use slot::index::{SlotIndex, SlotInsertion};
pub use slot::request::{SlotOperation, SlotReceipt, SlotRequest, SlotRequestId, SlotResult};
pub use slot::{HeldAt, SlotId, SlotObservation};

mod identity;
pub use identity::FlatId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cell(cell::Error),
    Cage(super::cage::Error),
    Content(ContentError),
    Pend(pend::Error),
    Source(crate::utils::allocator::treaty::Error),
    Capacity,
    Exhausted,
    Conflict,
    Scope,
    Gone,
    Shut,
}

impl From<super::cage::Error> for Error {
    fn from(error: super::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<cell::Error> for Error {
    fn from(error: cell::Error) -> Self {
        Self::Cell(error)
    }
}

impl From<ContentError> for Error {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<crate::utils::allocator::treaty::Error> for Error {
    fn from(error: crate::utils::allocator::treaty::Error) -> Self {
        Self::Source(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// The slot has never issued a Flat identity.
    Vacant,
    Living,
    Retiring,
    Retired,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Lifecycle {
    Living,
    Retiring(PageOffset),
    Retired,
}

impl Lifecycle {
    fn phase(self) -> Phase {
        match self {
            Self::Living => Phase::Living,
            Self::Retiring(_) => Phase::Retiring,
            Self::Retired => Phase::Retired,
        }
    }
}

// Closing bars new placements, conversions and maintenance. Existing
// ordinary slots can still be selected, transferred out or settled.
#[derive(Clone, Copy)]
enum Admission {
    Open,
    Existing,
}

struct Instance {
    id: FlatId,
    lifecycle: Lifecycle,
    retirement: &'static FlatRetirement,
    // A content source fixes the interpretation of this generation's
    // coordinates even before the first Slot or after the last Span.
    source: Option<Source>,
    span: Option<super::nest::SpanLocator>,
}

struct State {
    instance: Option<Instance>,
    slots: SlotIndex,
}

/// Prepaid resident instance and sparse SlotRecord storage. Only a fully
/// retired generation releases the slot for another publication.
pub struct FlatStorage {
    identity: usize,
    state: TurnLock<State>,
}

/// A trusted kernel binding to one exact Flat generation. It
/// contains no borrow of mutable instance or SlotRecord storage.
pub struct Flat {
    id: FlatId,
    pages: PageCount,
    granule: PageSize,
    slot: &'static FlatStorage,
}

impl State {
    fn instance(&self) -> Result<&Instance, Error> {
        self.instance.as_ref().ok_or(Error::Gone)
    }

    fn instance_mut(&mut self) -> Result<&mut Instance, Error> {
        self.instance.as_mut().ok_or(Error::Gone)
    }

    fn phase(&self) -> Phase {
        self.instance
            .as_ref()
            .map_or(Phase::Vacant, |instance| instance.lifecycle.phase())
    }

    fn admit_ordinary(&self, admission: Admission) -> Result<(), Error> {
        if self.instance()?.source.is_some() {
            return Err(Error::Scope);
        }
        match admission {
            Admission::Open => self.check_open(),
            Admission::Existing => Ok(()),
        }
    }

    fn check_instance(&self, id: FlatId) -> Result<(), Error> {
        if self.instance()?.id != id {
            return Err(Error::Gone);
        }
        Ok(())
    }

    fn check_open(&self) -> Result<(), Error> {
        if self.phase() != Phase::Living {
            return Err(Error::Shut);
        }
        Ok(())
    }

    fn original(&self, expected: HeldAt) -> Result<&SlotRecord, Error> {
        self.check_slot_scope(expected)?;
        self.slots.original(expected)
    }

    fn original_mut(&mut self, expected: HeldAt) -> Result<&mut SlotRecord, Error> {
        self.check_slot_scope(expected)?;
        self.slots.original_mut(expected)
    }

    fn check_slot_scope(&self, expected: HeldAt) -> Result<(), Error> {
        if !expected.in_scope(self.instance()?.id) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn prepare<'held>(
        &self,
        turn: TurnScope<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        self.admit_ordinary(Admission::Open)?;
        self.slots.prepare(turn, range)
    }

    fn publish<'held>(
        &mut self,
        turn: TurnScope<'held>,
        insertion: SlotInsertion<'held>,
        cell: Cell,
    ) -> HeldAt {
        self.admit_ordinary(Admission::Open)
            .expect("preflighted ordinary Flat");
        let slot = SlotRecord::ordinary(&insertion, cell);
        self.slots.publish(turn, insertion, slot)
    }

    fn publish_candidate<'held>(
        &mut self,
        turn: TurnScope<'held>,
        insertion: SlotInsertion<'held>,
        cell: Cell,
        request: CareRequestId,
    ) -> HeldAt {
        self.source().expect("preflighted content source");
        let slot = SlotRecord::candidate(&insertion, cell, request);
        self.slots.publish(turn, insertion, slot)
    }

    fn remove(&mut self, expected: HeldAt) -> Cell {
        self.slots.remove(expected)
    }
}

impl Flat {
    fn locked<'a>(&self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held.access(&self.slot.state).expect("original Flat slot");
        state.check_instance(self.id)?;
        Ok(state)
    }

    /// Rebind the same immutable coordinates inside Flat. No disposition,
    /// grant or DELETE authority is copied with this locator.
    fn rebind(&self) -> Self {
        Self { ..*self }
    }

    pub fn id(&self) -> FlatId {
        self.id
    }

    pub fn phase(&self) -> Result<Phase, Error> {
        self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.phase())
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/flat/instance.rs"]
mod tests;
