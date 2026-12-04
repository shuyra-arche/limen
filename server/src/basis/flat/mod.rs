//! Sparse logical holdings of unique physical dispositions.

use core::ptr;

use limen_treaty::model::{PageCount, PageOffset, PageRange, PageSize};

use super::{
    cell::{self, Cell},
    pend::{self, DirectSlot, HoldingAccess, HoldingLocator},
};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

mod authority;
mod content;
mod conversion;
mod holding;
mod maintenance;
pub(crate) use maintenance::PAIR_MAINTENANCE_TURNS;
mod retirement;
pub(in crate::basis) mod snapshot;

pub use authority::{FlatIssuer, FlatPermit, FlatRight};
pub(crate) use content::BoundSource;
use content::RecoveryContract;
pub use content::{
    ContentAction, ContentBoundary, ContentConfirmation, ContentConfirmationReceipt,
    ContentDecision, ContentDecisionId, ContentDisposition, ContentError, ContentEvidence,
    ContentEvidenceConsent, ContentEvidenceIssue, ContentEvidenceIssuer, ContentEvidenceOffer,
    ContentEvidencePermit, ContentEvidenceReceiver, ContentEvidenceRole, ContentHistoryCursor,
    ContentHistoryDiscovery, ContentPublication, ContentSpec, ContentState, ContentStorage,
    RECOVERY_ROLE_COUNT, RecoverableConstruction, RecoveryConsent, RecoveryHolding, RecoveryIssue,
    RecoveryIssuer, RecoveryOffer, RecoveryPermit, RecoveryReceiver, RecoveryReference,
    RecoveryRole,
};
pub use content::{RecoveryWindow, ResidentPage};
#[cfg(test)]
pub(crate) use conversion::tests::{interleave_merge, interleave_split};
pub use conversion::{ConversionReceipt, ConversionSource, FlatConversion};
use holding::Holding;
pub use holding::index::HoldingStorage;
use holding::index::{HoldingIndex, HoldingInsertion};
pub use holding::request::{
    HoldingOperation, HoldingReceipt, HoldingRequest, HoldingRequestId, HoldingResult,
};
pub use holding::{HeldAt, HoldingId, HoldingObservation};
pub(crate) use maintenance::maintenance_successor;
#[cfg(test)]
pub(crate) use maintenance::while_copy_executing;
pub use maintenance::{
    MaintenanceControl, MaintenanceCopy, MaintenanceOutcome, MaintenanceReceipt,
    MaintenanceReceiver, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
    MaintenanceResult, MaintenanceSlice, MaintenanceZero, cancel_maintenance_offer,
};
pub use retirement::{
    DeleteReceipt, FlatDelete, FlatRetirement, FlatReturn, RecoveryDeleteReceiver,
    RetirementMaintenance,
};

/// Exact logical space identity at one generation of its resident slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlatId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cell(cell::Error),
    Content(ContentError),
    Pend(pend::Error),
    Source(crate::metal::memory::allocator::treaty::Error),
    Capacity,
    Exhausted,
    Conflict,
    Scope,
    Gone,
    Shut,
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

impl From<crate::metal::memory::allocator::treaty::Error> for Error {
    fn from(error: crate::metal::memory::allocator::treaty::Error) -> Self {
        Self::Source(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// The slot has never issued a Flat identity.
    Vacant,
    Open,
    Shutting,
    Retired,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Lifecycle {
    Open,
    Shutting(PageOffset),
    Retired,
}

impl Lifecycle {
    fn phase(self) -> Phase {
        match self {
            Self::Open => Phase::Open,
            Self::Shutting(_) => Phase::Shutting,
            Self::Retired => Phase::Retired,
        }
    }
}

enum Contract {
    Ordinary,
    Recoverable(RecoveryContract),
}

struct Instance {
    id: FlatId,
    lifecycle: Lifecycle,
    contract: Contract,
}

struct State {
    instance: Option<Instance>,
    holdings: HoldingIndex,
}

/// Prepaid resident instance and sparse Holding storage. Only a fully
/// retired generation releases the slot for another publication.
pub struct FlatSlot {
    identity: usize,
    state: TurnLock<State>,
}

/// A trusted kernel binding to one exact Ordinary Flat generation. It
/// contains no borrow of mutable instance or Holding storage.
pub struct Flat {
    id: FlatId,
    pages: PageCount,
    granule: PageSize,
    slot: &'static FlatSlot,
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

    fn check_ordinary(&self) -> Result<(), Error> {
        if !matches!(self.instance()?.contract, Contract::Ordinary) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn check_instance(&self, id: FlatId) -> Result<(), Error> {
        if self.instance()?.id != id {
            return Err(Error::Gone);
        }
        Ok(())
    }

    fn check_open(&self) -> Result<(), Error> {
        if self.phase() != Phase::Open {
            return Err(Error::Shut);
        }
        Ok(())
    }

    fn original(&self, expected: HeldAt) -> Result<&Holding, Error> {
        self.check_holding_scope(expected)?;
        self.holdings.original(expected)
    }

    fn original_mut(&mut self, expected: HeldAt) -> Result<&mut Holding, Error> {
        self.check_holding_scope(expected)?;
        self.holdings.original_mut(expected)
    }

    fn check_holding_scope(&self, expected: HeldAt) -> Result<(), Error> {
        if !expected.in_scope(self.instance()?.id) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn prepare(&self, range: PageRange) -> Result<HoldingInsertion, Error> {
        self.check_ordinary()?;
        self.prepare_interval(range)
    }

    fn prepare_interval(&self, range: PageRange) -> Result<HoldingInsertion, Error> {
        self.check_open()?;
        self.holdings.prepare(range)
    }

    fn publish(&mut self, insertion: HoldingInsertion, cell: Cell) -> HeldAt {
        self.check_ordinary().expect("preflighted ordinary Flat");
        self.holdings.publish(insertion, cell, None)
    }

    fn publish_candidate(
        &mut self,
        insertion: HoldingInsertion,
        cell: Cell,
        request: MaintenanceRequestId,
    ) -> HeldAt {
        self.recovery_contract()
            .expect("preflighted Recoverable Flat");
        self.holdings.publish(insertion, cell, Some(request))
    }

    fn remove(&mut self, expected: HeldAt) -> Cell {
        self.holdings.remove(expected)
    }
}

impl FlatSlot {
    pub fn new<const CAPACITY: usize>(
        storage: &'static mut HoldingStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let identity = ptr::from_ref(storage).addr();
        let id = FlatId {
            slot: identity,
            generation: Generation::FIRST,
        };
        let holdings = HoldingIndex::new(id, storage)?;
        Ok(Self {
            identity,
            state: TurnLock::new(State {
                instance: None,
                holdings,
            }),
        })
    }

    /// Publish the new instance and its original independent full-range
    /// DELETE owner in the same commit.
    pub fn publish(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, FlatDelete), Error> {
        let full = PageRange::new(PageOffset::new(0), PageOffset::new(pages.get()))
            .ok_or(Error::Capacity)?;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Flat slot");
        retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            retirement.preflight_publication(held)?;
            let state = held.access(&self.state).expect("original Flat slot");
            let id = self.next_identity(state)?;
            self.install(state, id, Contract::Ordinary);
            let flat = Flat {
                id,
                pages,
                granule,
                slot: self,
            };
            let delete = retirement.publish(held, &flat, full);
            Ok((flat, FlatIssuer { flat: id, pages }, delete))
        })?
    }

    fn next_identity(&self, state: &State) -> Result<FlatId, Error> {
        let generation = match &state.instance {
            None => Generation::FIRST,
            Some(instance) if instance.lifecycle == Lifecycle::Retired => {
                Generation::next(Some(instance.id.generation)).ok_or(Error::Exhausted)?
            }
            Some(_) => return Err(Error::Conflict),
        };
        Ok(FlatId {
            slot: self.identity,
            generation,
        })
    }

    fn install(&self, state: &mut State, id: FlatId, contract: Contract) {
        assert_eq!(self.next_identity(state), Ok(id));
        assert!(state.holdings.is_empty());
        if state.instance.is_some() {
            state.holdings.recycle(id);
        }
        state.instance = Some(Instance {
            id,
            lifecycle: Lifecycle::Open,
            contract,
        });
    }
}

impl Flat {
    fn locked<'a>(&self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let state = held.access(&self.slot.state).expect("original Flat slot");
        state.check_instance(self.id)?;
        Ok(state)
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
