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
pub(in crate::basis) use continuation::LeaveSeal;
#[cfg(test)]
pub(in crate::basis) use continuation::TEST_SEAL;
pub(crate) use continuation::{CallResult, RETURN_WORDS};
pub(crate) use continuation::{
    FundedWaitOutcome, FundedWaitReply, UnitReservation, Units, WaitDestination,
};
pub use continuation::{KernelPool, Stacks, UnitRecord, fault};
pub use inspection::{InspectionStorage, ObserverStorage};
pub(crate) use inspection::{Observation, ObservationLocator};
pub(crate) use locator::UnitLocator;
pub use pool::Pool;
pub(crate) use pool::PoolState;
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

/// A slot keeps its generation and prepaid member and inspection storage
/// across reuse. Only a published generation has a Unit.
pub struct Record<Binding, Material> {
    generation: Option<NonZeroU64>,
    state: RecordState<Unit<Binding, Material>>,
    members: Members,
    inspection: Inspection,
}

enum RecordState<U> {
    Vacant(Option<Slot>),
    Reserved,
    Present(U),
    Retired,
}

impl<Binding, Material> Record<Binding, Material> {
    pub const EMPTY: Self = Self {
        generation: None,
        state: RecordState::Vacant(None),
        members: Members::Inline(None),
        inspection: Inspection::EMPTY,
    };

    fn unit(&mut self) -> Result<&mut Unit<Binding, Material>, Error> {
        match &mut self.state {
            RecordState::Present(unit) => Ok(unit),
            _ => Err(Error::Gone),
        }
    }
}

/// Identity is resolved once from the protected pool, slot and generation.
struct Unit<Binding, Material> {
    origin: Origin,
    custody: Custody,
    execution: Execution<Binding, Material>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Custody {
    Pool,
    Delegated,
}

enum Execution<Binding, Material> {
    Held {
        binding: Binding,
        material: Material,
        phase: Phase,
    },
    Released(End),
}

enum Phase {
    Living,
    Ending(End),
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

impl<Binding, Material> Unit<Binding, Material> {
    fn lifecycle(&self) -> Lifecycle {
        match self.execution {
            Execution::Held {
                phase: Phase::Living,
                ..
            } => Lifecycle::Living,
            Execution::Held {
                phase: Phase::Ending(_),
                ..
            } => Lifecycle::Ending,
            Execution::Released(end) => Lifecycle::Ended(end),
        }
    }

    fn living(&mut self) -> Result<(&mut Binding, &mut Material), Error> {
        match &mut self.execution {
            Execution::Held {
                binding,
                material,
                phase: Phase::Living,
            } => Ok((binding, material)),
            _ => Err(Error::NotLive),
        }
    }

    fn ending_binding(&mut self) -> Result<&mut Binding, Error> {
        match &mut self.execution {
            Execution::Held {
                binding,
                phase: Phase::Ending(_),
                ..
            } => Ok(binding),
            _ => Err(Error::NotEnding),
        }
    }

    fn delegate(&mut self) -> Result<(), Error> {
        self.living()?;
        if self.custody == Custody::Delegated {
            return Err(Error::Custody);
        }
        self.custody = Custody::Delegated;
        Ok(())
    }

    /// Fix the first cause in place. The binding and material stay held.
    fn begin_end(&mut self, end: End) -> Result<(), Error> {
        match &mut self.execution {
            Execution::Held {
                phase: phase @ Phase::Living,
                ..
            } => *phase = Phase::Ending(end),
            Execution::Held {
                phase: Phase::Ending(first),
                ..
            }
            | Execution::Released(first)
                if *first == end => {}
            _ => return Err(Error::NotLive),
        }
        Ok(())
    }

    /// The pool restores material and removes the supervision edge under
    /// the same Turn before another observer can see the retained End.
    fn finish_end(&mut self) -> Result<Option<(Binding, Material)>, Error> {
        let end = match self.execution {
            Execution::Held {
                phase: Phase::Ending(end),
                ..
            } => end,
            Execution::Released(_) => return Ok(None),
            _ => return Err(Error::NotEnding),
        };
        let Execution::Held {
            binding, material, ..
        } = core::mem::replace(&mut self.execution, Execution::Released(end))
        else {
            unreachable!("validated ending Unit")
        };
        Ok(Some((binding, material)))
    }
}

impl<Binding: 'static, Material: 'static, Supply> PoolState<Binding, Material, Supply> {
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
        assert!(matches!(record.state, RecordState::Reserved));
        assert_eq!(record.generation, Some(id.generation));
        if let Some(supervisor) = origin.supervisor {
            self.records[supervisor.slot()].members.insert(id);
        }
        let record = &mut self.records[id.slot()];
        record.state = RecordState::Present(Unit {
            origin,
            custody: Custody::Pool,
            execution: Execution::Held {
                binding,
                material,
                phase: Phase::Living,
            },
        });
        id
    }

    pub(crate) fn lifecycle(&mut self, id: UnitId) -> Result<Lifecycle, Error> {
        Ok(self.unit(id)?.lifecycle())
    }

    pub(crate) fn binding(&mut self, id: UnitId) -> Result<Option<&Binding>, Error> {
        Ok(match &self.unit(id)?.execution {
            Execution::Held { binding, .. } => Some(binding),
            Execution::Released(_) => None,
        })
    }

    pub(crate) fn ending_binding(&mut self, id: UnitId) -> Result<&Binding, Error> {
        Ok(self.unit(id)?.ending_binding()?)
    }

    pub(crate) fn live_binding(&mut self, id: UnitId) -> Result<&Binding, Error> {
        Ok(self.unit(id)?.living()?.0)
    }

    pub(crate) fn require_live(&mut self, id: UnitId) -> Result<(), Error> {
        self.unit(id)?.living().map(|_| ())
    }

    pub(crate) fn begin_end(&mut self, id: UnitId, end: End) -> Result<(), Error> {
        self.unit(id)?.begin_end(end)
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
        let unit = self.unit(id)?;
        let supervisor = unit.origin.supervisor;
        let Some((binding, material)) = unit.finish_end()? else {
            return Ok(None);
        };
        restore(&mut self.supply, material);
        if let Some(supervisor) = supervisor {
            let parent = self
                .record(supervisor)
                .expect("original supervisor retained by edge");
            parent.members.remove(id);
        }
        Ok(Some(binding))
    }

    pub(crate) fn reap(&mut self, id: UnitId) -> Result<End, Error> {
        let record = self.record(id)?;
        let Execution::Released(end) = record.unit()?.execution else {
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
        self.reap_with_custody(unit, Custody::Pool)
    }

    fn reap_with_custody(&self, unit: UnitId, custody: Custody) -> Result<End, Error> {
        let reap = |units: &mut PoolState<Binding, Material, Supply>| {
            let current = units.unit(unit)?;
            if !matches!(current.execution, Execution::Released(_)) {
                return Err(Error::NotEnded);
            }
            if current.custody != custody {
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
        pool.reap_with_custody(self.0, Custody::Delegated)
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/lifecycle.rs"]
mod tests;
