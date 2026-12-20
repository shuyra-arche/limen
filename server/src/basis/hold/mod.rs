//! Hold a unique disposition at an exact logical position. The holding,
//! its active maintenance link and any published content share protection.
//! The logical layout and identity comparisons live in basis::flat.

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{PageCount, PageSize},
};

use super::{
    material::{self, Disposition},
    pend::{self, HoldingAccess},
};
use crate::utils::{
    identity::treaty::{Generation, Outcome},
    index::lane::Lane,
    sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnScope, TurnWorkspace,
    },
};

mod authority;
mod construction;
pub use construction::{FlatObject, FlatObjectSlot};
pub(in crate::basis) mod maintenance;

mod conversion;
pub mod data;
mod slot;
pub(crate) use maintenance::PAIR_MAINTENANCE_TURNS;
mod result;
mod storage;
use storage::State;
mod retirement;
pub(in crate::basis) mod snapshot;

use super::care::{CareControl, CareReceiver, CareRequest, CareRequestId, CareResult};
pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{FlatIssuer, FlatPermit, FlatRight};
#[cfg(test)]
pub(crate) use conversion::tests::{interleave_merge, interleave_split};
pub use conversion::{ConversionReceipt, ConversionSource, FlatConversion};
use data::Source;
pub use data::{
    ContentConfirmation, ContentConfirmationReceipt, ContentError, ContentEvidenceConsent,
    ContentEvidenceIssue, ContentEvidenceIssuer, ContentEvidenceOffer, ContentEvidenceReceiver,
    ContentEvidenceRole, ContentHistoryCursor, ContentHistoryDiscovery, ContentStorage, Decision,
    Publication, RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoverableObject, RecoveryConsent,
    RecoveryHolding, RecoveryIssue, RecoveryIssuer, RecoveryOffer, RecoveryPermit,
    RecoveryReceiver, RecoveryReference, RecoveryRole,
};
pub(super) use data::{EvidenceIssueSeal, FoundingSeal};
pub use data::{RecoveryWindow, ResidentPage};
pub(crate) use maintenance::maintenance_successor;
pub use retirement::{
    DeleteReceipt, FlatDelete, FlatRetirement, FlatReturn, RecoveryDeleteReceiver,
    RetirementMaintenance, RetirementProgress,
};
use slot::SlotRecord;
use slot::index::SlotInsertion;
pub use slot::index::SlotStorage;
pub use slot::request::{SlotOperation, SlotReceipt, SlotRequest, SlotRequestId, SlotResult};
pub use slot::{HeldAt, SlotObservation};

mod identity;
pub use identity::FlatId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cell(material::Error),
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

impl From<material::Error> for Error {
    fn from(error: material::Error) -> Self {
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

struct Instance {
    // Every placement, including replacement, spends this common budget.
    // DELETE closes issuance before any exit. No count can be spent after
    // that transition, even if every physical Slot becomes available.
    issuance: Outcome<core::convert::Infallible, Option<Generation>, ()>,
    retirement: &'static FlatRetirement,
    // A content source fixes the interpretation of this generation's
    // coordinates even before the first Slot or after the last Span.
    source: Option<Source>,
}

/// Prepaid resident instance and sparse SlotRecord storage. Only a fully
/// retired generation releases the slot for another publication.
pub type FlatStorage = storage::Position<State>;

/// A trusted kernel binding to one exact Flat generation. It
/// contains no borrow of mutable instance or SlotRecord storage.
pub struct Flat {
    id: FlatId,
    layout: super::flat::Layout,
}

impl State {
    fn instance(&self) -> Result<&Instance, Error> {
        self.instance.as_ref().ok_or(Error::Gone)
    }

    fn instance_mut(&mut self) -> Result<&mut Instance, Error> {
        self.instance.as_mut().ok_or(Error::Gone)
    }

    fn phase(&self) -> Phase {
        match self.instance.as_ref().map(|instance| instance.issuance) {
            None => Phase::Vacant,
            Some(Outcome::Ready(_)) => Phase::Living,
            Some(Outcome::Closing(())) => Phase::Retiring,
            Some(Outcome::Vacant) => Phase::Retired,
        }
    }

    fn issued(&self) -> Result<Option<Generation>, Error> {
        self.instance()?
            .issuance
            .ready()
            .copied()
            .ok_or(Error::Shut)
    }

    // The instance fixes the mode of every Slot until the index is
    // empty. Only a new publication can choose a different source.
    fn recoverable(&self) -> Result<bool, Error> {
        Ok(self.instance()?.source.is_some())
    }

    // Closing bars new placements, conversions and maintenance. Existing
    // ordinary slots can still be selected, transferred out or settled.
    fn check_ordinary(&self) -> Result<(), Error> {
        if self.recoverable()? {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn admit_ordinary(&self) -> Result<(), Error> {
        self.check_ordinary()?;
        self.check_open()
    }

    fn check_instance(&self, id: FlatId) -> Result<(), Error> {
        if self.slots.records().scope() != Some(id) {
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

    fn check_slot_scope(&self, expected: HeldAt) -> Result<(), Error> {
        match self.slots.records().scope() {
            None => Err(Error::Gone),
            Some(id) if id != expected.flat() => Err(Error::Scope),
            Some(_) => Ok(()),
        }
    }

    fn prepare<'held>(
        &self,
        turn: TurnScope<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        self.admit_ordinary()?;
        self.prepare_slot(turn, range)
    }

    fn publish<'held>(
        &mut self,
        turn: TurnScope<'held>,
        insertion: SlotInsertion<'held>,
        cell: Disposition,
    ) -> HeldAt {
        self.admit_ordinary().expect("preflighted ordinary Flat");
        self.publish_slot(turn, insertion, cell, None)
    }

    fn publish_candidate<'held>(
        &mut self,
        turn: TurnScope<'held>,
        insertion: SlotInsertion<'held>,
        cell: Disposition,
        request: CareRequestId,
    ) -> HeldAt {
        self.publish_slot(turn, insertion, cell, Some(request))
    }
}

impl Flat {
    fn bind(id: FlatId, pages: PageCount, granule: PageSize) -> Self {
        Self {
            id,
            layout: super::flat::Layout::new(pages, granule),
        }
    }

    fn locked<'a>(&self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held
            .access(&self.id.storage().state)
            .expect("original Flat slot");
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
        self.id.storage().state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok(state.phase())
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/hold/instance.rs"]
mod tests;
