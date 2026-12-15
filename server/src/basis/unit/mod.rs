//! One Unit generation owns its execution from publication through Ending.
//! BeginEnd fixes the cause. FinishEnd returns the material and removes the
//! supervision edge. Reap can release the slot only after retained observers
//! and members are gone. Room owns placement independently of this lifecycle.

mod admission;
pub use admission::FirstAdmission;
pub(crate) use admission::Submission;
mod authority;
mod binding;
mod continuation;
pub mod founding;
mod inspection;
mod locator;
mod pool;
mod supervision;

pub(super) use authority::{DeriveSeal, IssueSeal};
pub use authority::{PermitError, PublishedUnit, UnitPermit, UnitRights};
pub use binding::KernelBinding;
pub(crate) use binding::{Affinity, ExecutionMemory};
pub(crate) use continuation::{CallResult, RETURN_WORDS};
pub(crate) use continuation::{
    FundedWaitOutcome, FundedWaitReply, UnitReservation, Units, WaitDestination,
};
pub use continuation::{KernelPool, Stacks, UnitRecord, fault};
pub use inspection::{InspectionStorage, ObserverStorage};
pub(crate) use inspection::{Observation, ObservationLocator};
pub(crate) use locator::UnitLocator;
pub use pool::Pool;
pub(crate) use pool::Records;
#[cfg(test)]
pub(crate) use pool::room_units;
pub use supervision::{MemberPage, MemberStorage, Origin};

use crate::utils::{identity::treaty::Slot, sync::treaty::TurnAcquireError};
use core::num::NonZeroU64;
use inspection::Inspection;
use metal::model::InternalAddress;
use pool::Reservation;
use supervision::Members;

/// The placement policy supplied for this Unit pool.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum KernelProfile {
    Direct,
    /// Retain the original Context and its actual source throughout execution.
    Context,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Capacity,
    IdentityExhausted,
    Gone,
    NotLive,
    NotEnding,
    NotEnded,
    MembersRemaining,
    PageSize,
    WaitResult,
    CallState,
    Inspected,
    Custody,
    Inspection(crate::basis::pend::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Scope(usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitId {
    scope: Scope,
    slot: Slot,
    generation: NonZeroU64,
}

/// Unit bindings do not change within one live Unit generation. This is
/// not an authority and does not keep the binding or the Unit alive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ExecutionBindingId(UnitId);

impl UnitId {
    pub(crate) fn binding(self) -> ExecutionBindingId {
        ExecutionBindingId(self)
    }

    pub(crate) fn scope(self) -> Scope {
        self.scope
    }

    fn slot(self) -> usize {
        self.slot.index()
    }

    /// Stable ordering key inside the Unit's already-validated scope.
    pub(crate) fn index_key(self) -> (usize, NonZeroU64) {
        (self.slot.index(), self.generation)
    }
}

/// Actual resident Unit record storage, supplied independently of stacks.
pub struct Record<Binding, Material> {
    generation: Option<NonZeroU64>,
    state: State<Execution<Binding, Material>>,
    origin: Origin,
    hosted: bool,
    members: Members,
    inspection: Inspection,
}

impl<Binding, Material> Record<Binding, Material> {
    pub const EMPTY: Self = Self {
        generation: None,
        state: State::Vacant(None),
        origin: Origin {
            creator: None,
            supervisor: None,
        },
        hosted: false,
        members: Members::Inline(None),
        inspection: Inspection::EMPTY,
    };
}

/// The live or ending Unit owns these two pieces as one execution.
struct Execution<Binding, Material> {
    binding: Binding,
    material: Material,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Faulted(ExecutionFault),
    Returned { value: u64 },
    Cancelled,
}

/// The normalized value an observer may keep after all machine state is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecutionFault {
    pub instruction: Option<InternalAddress>,
    pub cause: ExecutionCause,
    pub reason: FaultReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionCause {
    Page,
    Access,
    Misaligned,
    IllegalInstruction,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultReason {
    Unsupported,
    MissingInformation,
    InspectionUnavailable,
    NoRecoveryPath,
    DeliveryUnavailable,
    SourceShut,
    TimedOut,
    HandlerGone,
}

impl ExecutionFault {
    /// The captured instruction and fault address belong to supervisor Work.
    /// They remain available to its trusted dispatcher in the machine report.
    pub(crate) fn kernel_page(reason: FaultReason) -> Self {
        Self {
            instruction: None,
            cause: ExecutionCause::Page,
            reason,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lifecycle {
    Living,
    Ending,
    Ended(End),
}

/// Vacant, Reserved and Retired describe storage only. A published
/// generation exposes exactly its Lifecycle, never a second copy of it.
enum State<Execution> {
    Vacant(Option<Slot>),
    Reserved,
    Retired,
    Living(Execution),
    Ending { end: End, execution: Execution },
    Ended(End),
}

impl<Execution> State<Execution> {
    fn lifecycle(&self) -> Result<Lifecycle, Error> {
        match self {
            Self::Living(_) => Ok(Lifecycle::Living),
            Self::Ending { .. } => Ok(Lifecycle::Ending),
            Self::Ended(end) => Ok(Lifecycle::Ended(*end)),
            Self::Vacant(_) | Self::Reserved | Self::Retired => Err(Error::Gone),
        }
    }

    fn begin_end(&mut self, end: End) -> Result<(), Error> {
        match self {
            Self::Living(_) => {}
            Self::Ending { end: accepted, .. } | Self::Ended(accepted) if *accepted == end => {
                return Ok(());
            }
            _ => return Err(Error::NotLive),
        }
        let Self::Living(execution) = core::mem::replace(self, Self::Vacant(None)) else {
            unreachable!()
        };
        *self = Self::Ending { end, execution };
        Ok(())
    }

    /// Called under the record owner's protection after its actual external
    /// obligations have settled. The caller must return the original material
    /// before making the protected End observable.
    fn finish_end(&mut self) -> Result<Option<Execution>, Error> {
        let end = match self {
            Self::Ending { end, .. } => *end,
            Self::Ended(_) => return Ok(None),
            _ => return Err(Error::NotEnding),
        };
        let Self::Ending { execution, .. } = core::mem::replace(self, Self::Ended(end)) else {
            unreachable!()
        };
        Ok(Some(execution))
    }
}

impl<Binding: 'static, Material: 'static, Supply> Records<Binding, Material, Supply> {
    /// The caller has revalidated the origin under this same Unit Turn.
    pub(crate) fn commit_reserved(
        &mut self,
        reservation: Reservation<Material>,
        binding: Binding,
        origin: Origin,
    ) -> UnitId {
        let Reservation { id, material } = reservation;
        assert_eq!(id.scope, self.scope);
        let record = &self.records[id.slot()];
        assert!(matches!(record.state, State::Reserved));
        assert_eq!(record.generation, Some(id.generation));
        if let Some(supervisor) = origin.supervisor {
            self.records[supervisor.slot()].members.insert(id);
        }
        let record = &mut self.records[id.slot()];
        record.state = State::Living(Execution { binding, material });
        record.hosted = false;
        record.origin = origin;
        id
    }

    pub(crate) fn lifecycle(&mut self, id: UnitId) -> Result<Lifecycle, Error> {
        self.record(id)?.state.lifecycle()
    }

    pub(crate) fn binding(&mut self, id: UnitId) -> Result<Option<&Binding>, Error> {
        Ok(match &mut self.record(id)?.state {
            State::Living(bound)
            | State::Ending {
                execution: bound, ..
            } => Some(&bound.binding),
            State::Ended(_) => None,
            State::Vacant(_) | State::Reserved | State::Retired => unreachable!(),
        })
    }

    pub(crate) fn ending_binding(&mut self, id: UnitId) -> Result<&Binding, Error> {
        match &mut self.record(id)?.state {
            State::Ending { execution, .. } => Ok(&execution.binding),
            _ => Err(Error::NotEnding),
        }
    }

    pub(crate) fn live_binding(&mut self, id: UnitId) -> Result<&Binding, Error> {
        match &mut self.record(id)?.state {
            State::Living(bound) => Ok(&bound.binding),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn require_live(&mut self, id: UnitId) -> Result<(), Error> {
        if matches!(self.record(id)?.state, State::Living(_)) {
            Ok(())
        } else {
            Err(Error::NotLive)
        }
    }

    pub(crate) fn begin_end(&mut self, id: UnitId, end: End) -> Result<(), Error> {
        self.record(id)?.state.begin_end(end)
    }

    /// Cross verifies that Room released the admission and the original
    /// machine obligations are settled. Native finish_end in continuation
    /// returns the stack here, under the same protection as the End and
    /// supervision edge. The caller releases the returned binding.
    fn finish_with(
        &mut self,
        id: UnitId,
        restore: impl FnOnce(&mut Supply, Material),
    ) -> Result<Option<Binding>, Error> {
        let record = self.record(id)?;
        let supervisor = record.origin.supervisor;
        let Some(execution) = record.state.finish_end()? else {
            return Ok(None);
        };
        restore(&mut self.supply, execution.material);
        if let Some(supervisor) = supervisor {
            let parent = self
                .record(supervisor)
                .expect("original supervisor retained by edge");
            parent.members.remove(id);
        }
        Ok(Some(execution.binding))
    }

    pub(crate) fn reap(&mut self, id: UnitId) -> Result<End, Error> {
        let record = self.record(id)?;
        let State::Ended(end) = record.state else {
            return Err(Error::NotEnded);
        };
        if !record.members.is_empty() {
            return Err(Error::MembersRemaining);
        }
        if record.inspection.retained() {
            return Err(Error::Inspected);
        }
        self.release_slot(id);
        Ok(end)
    }
}

impl<Binding: 'static, Material: 'static, Supply> Pool<Binding, Material, Supply> {
    pub fn lifecycle(&self, unit: UnitId) -> Result<Lifecycle, Error> {
        self.state.acquire(|units| units.lifecycle(unit))?
    }

    pub fn reap(&self, unit: UnitId) -> Result<End, Error> {
        self.reap_with_custody(unit, false)
    }

    fn reap_with_custody(&self, unit: UnitId, returned: bool) -> Result<End, Error> {
        let reap = |units: &mut Records<Binding, Material, Supply>| {
            let record = units.record(unit)?;
            if !matches!(record.state, State::Ended(_)) {
                return Err(Error::NotEnded);
            }
            if record.hosted != returned {
                return Err(Error::Custody);
            }
            units.reap(unit)
        };
        match self.state.acquire(reap)? {
            Err(Error::Inspected) => {
                self.collect_inspect(unit)?;
                self.state.acquire(reap)?
            }
            result => result,
        }
    }
}

/// Original custody of one hosted Unit generation. A live Unit retains its binding.
pub struct UnitCustody(UnitId);

impl UnitCustody {
    pub fn unit(&self) -> UnitId {
        self.0
    }

    pub fn reap<B: 'static, M: 'static, S>(&self, pool: &Pool<B, M, S>) -> Result<End, Error> {
        pool.reap_with_custody(self.0, true)
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/lifecycle.rs"]
mod tests;
