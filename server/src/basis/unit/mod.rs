//! Identity, continuation lifetime and the single terminal decision.

use core::num::NonZeroU64;

#[cfg(target_arch = "riscv64")]
pub mod fault;
mod members;
pub mod first_issue;
mod permit;
mod stack;
use crate::metal::{
    processor::treaty::Continuation,
    sync::treaty::{TurnAcquireError, TurnLock},
};
use members::Members;
pub use members::{MemberPage, MemberStorage};
pub(crate) use permit::INSPECT_BRANCHES;
use permit::Inspection;
pub use permit::{PermitError, UnitPermit, UnitRights};
pub use stack::Stacks;
use stack::{StackLease, StackPool};

use crate::metal::identity::treaty::Slot;
use crate::{
    basis::{
        cage::{CageBinding, CageRef},
        nest::{ContextId, ExecutionRef, NestId},
        room::FundId,
        sign::{TickOutcome, TickWaitId, UnitObservation, UnitWaitId, UnitWaitOutcome},
    },
    metal::processor::treaty::{ProcessorId, extension::Lease},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Scope(usize);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitId {
    scope: Scope,
    slot: Slot,
    generation: NonZeroU64,
}

impl UnitId {
    pub(crate) fn scope(self) -> Scope {
        self.scope
    }

    pub(super) fn slot(self) -> usize {
        self.slot.index()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    #[cfg(all(target_arch = "riscv64", limen_target))]
    Faulted(crate::metal::processor::treaty::PageFaultReport),
    Returned {
        value: u64,
    },
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lifecycle {
    Live,
    Ending,
    Ended(End),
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
    Inspected,
    Inspection(crate::basis::pend::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

enum State<Binding> {
    Vacant(Option<Slot>),
    Reserved,
    Retired,
    Live(Binding),
    Ending { end: End, binding: Binding },
    Ended(End),
}

/// Creation identities are historical values. Neither role grants authority
/// over the child or retains its creator's record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Origin {
    pub creator: Option<UnitId>,
    pub supervisor: Option<UnitId>,
}

/// Actual resident Unit record storage, supplied independently of stacks.
pub struct UnitRecord<Binding> {
    generation: Option<NonZeroU64>,
    state: State<Bound<Binding>>,
    origin: Origin,
    members: Members,
    inspection: Inspection,
}

impl<Binding> UnitRecord<Binding> {
    pub const EMPTY: Self = Self {
        generation: None,
        state: State::Vacant(None),
        origin: Origin {
            creator: None,
            supervisor: None,
        },
        members: Members::Inline(None),
        inspection: Inspection::EMPTY,
    };
}

struct Bound<Binding> {
    binding: Binding,
    stack: StackLease,
    // A withdrawn, already-entered continuation must run again or be
    // explicitly abandoned. Its obligation belongs to the Unit across admissions.
    resume: Option<Resume>,
}

enum Resume {
    Stack,
    Tick(TickWaitId, TickOutcome),
    Unit(UnitWaitId, UnitWaitOutcome),
}

/// The placement policy supplied for this Unit pool.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum KernelProfile {
    Direct,
    /// Retain the original Context and its actual source throughout execution.
    Context,
}

/// The dispatch class appointed when publishing the original Unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Queue {
    Ordinary,
    Funded(FundId),
}

/// One admitted execution environment. Direct execution relies on the trusted
/// entry's resident code, stack and machine-profile contract. A Context keeps
/// its logical reference and the exact native association together; neither
/// half can be published or replaced independently during the Unit's lifetime.
pub(crate) enum ExecutionMemory<Native> {
    Direct,
    Context {
        reference: ExecutionRef,
        native: Native,
    },
}

impl<Native> ExecutionMemory<Native> {
    pub(crate) fn reference(&self) -> Option<&ExecutionRef> {
        match self {
            Self::Direct => None,
            Self::Context { reference, .. } => Some(reference),
        }
    }

    pub(crate) fn context(&self) -> Option<ContextId> {
        self.reference().map(ExecutionRef::context)
    }
}

impl<Native: Copy> ExecutionMemory<Native> {
    pub(crate) fn native(&self) -> Option<Native> {
        match self {
            Self::Direct => None,
            Self::Context { native, .. } => Some(*native),
        }
    }
}

/// Trusted entry and actual execution binding retained by one Unit.
pub struct KernelBinding<Entry, Native> {
    #[cfg(target_arch = "riscv64")]
    pub(crate) fault: Option<&'static fault::FaultSlot>,
    pub(crate) entry: Entry,
    pub(crate) stoppable: bool,
    pub(crate) affinity: Option<ProcessorId>,
    pub(crate) queue: Queue,
    pub(crate) memory: ExecutionMemory<Native>,
    pub(crate) cage: Option<CageBinding>,
    pub(crate) span: Option<(usize, usize)>,
    pub(crate) extension: Option<Lease>,
}

/// Independently supplied Unit records and the stacks they own.
pub struct Pool<Binding: 'static> {
    pub(crate) state: TurnLock<Units<Binding>>,
    pub(crate) profile: KernelProfile,
    pub(crate) scope: Scope,
}

impl<Binding: 'static> Pool<Binding> {
    pub(crate) fn new(state: Units<Binding>, profile: KernelProfile) -> Self {
        let scope = state.scope();
        Self {
            state: TurnLock::new(state),
            profile,
            scope,
        }
    }

    pub fn lifecycle(&self, unit: UnitId) -> Result<Lifecycle, Error> {
        self.state.acquire(|units| units.lifecycle(unit))?
    }

    pub fn origin(&self, unit: UnitId) -> Result<Origin, Error> {
        self.state.acquire(|units| Ok(units.record(unit)?.origin))?
    }

    /// Sample the first outstanding direct member.
    pub fn member(&self, supervisor: UnitId) -> Result<Option<UnitId>, Error> {
        self.state
            .acquire(|units| Ok(units.record(supervisor)?.members.first()))?
    }

    /// Copy a page of direct members strictly after the supplied identity.
    pub fn members(
        &self,
        supervisor: UnitId,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        self.state
            .acquire(|units| units.members(supervisor, after, output))?
    }

    /// Closing admission at BeginEnd and settling the last direct edge are
    /// independent of publishing the supervisor's own End.
    pub fn drained(&self, supervisor: UnitId) -> Result<bool, Error> {
        self.state.acquire(|units| {
            let record = units.record(supervisor)?;
            Ok(!matches!(record.state, State::Live(_)) && record.members.first().is_none())
        })?
    }

    pub fn reap(&self, unit: UnitId) -> Result<End, Error> {
        match self.state.acquire(|units| units.reap(unit))? {
            Err(Error::Inspected) => {
                self.collect_inspect(unit)?;
                self.state.acquire(|units| units.reap(unit))?
            }
            result => result,
        }
    }
}

impl<Entry: 'static, Native: 'static> Pool<KernelBinding<Entry, Native>> {
    /// Observe the original Nest while the exact Unit retains its binding.
    pub fn nest(&self, unit: UnitId) -> Result<Option<NestId>, Error> {
        Ok(self.context(unit)?.map(ContextId::nest))
    }

    /// Logical access environment retained until the Unit's original Ended commit.
    pub fn context(&self, unit: UnitId) -> Result<Option<ContextId>, Error> {
        self.state.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.memory.context()))
        })?
    }

    /// Observe the original Cage while the exact Unit retains its binding.
    pub fn cage(&self, unit: UnitId) -> Result<Option<CageRef>, Error> {
        self.state.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.cage.as_ref().map(CageBinding::reference)))
        })?
    }
}

pub(crate) struct UnitReservation {
    pub(crate) id: UnitId,
    stack: StackLease,
}

impl<Entry: 'static, Native: 'static> Units<KernelBinding<Entry, Native>> {
    /// A cancellation selected while this trusted cooperative entry still
    /// owns its stack. Only its contracted cutpoint can make the real leave.
    pub(crate) fn stopping_stack(
        &mut self,
        unit: UnitId,
    ) -> Result<Option<&'static Continuation>, Error> {
        match &self.record(unit)?.state {
            State::Ending {
                end: End::Cancelled,
                binding,
            } if binding.binding.stoppable => Ok(Some(binding.stack.context())),
            _ => Ok(None),
        }
    }
}

pub(crate) struct Units<Binding: 'static> {
    scope: Scope,
    records: &'static mut [UnitRecord<Binding>],
    free: Option<Slot>,
    retired: usize,
    stacks: StackPool,
}

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn accepts(records: &[UnitRecord<Binding>]) -> bool {
        !records.is_empty()
            && Slot::new(records.len() - 1).is_some()
            && records.iter().all(|record| {
                record.generation.is_none() && matches!(record.state, State::Vacant(None))
            })
    }

    pub(crate) fn new<const N: usize>(
        stacks: &'static mut Stacks<N>,
        records: &'static mut [UnitRecord<Binding>],
    ) -> Self {
        assert!(Self::accepts(records));
        let scope = Scope(records.as_ptr().addr());
        let mut free = None;
        for (index, record) in records.iter_mut().enumerate().rev() {
            record.state = State::Vacant(free);
            free = Slot::new(index);
        }
        Self {
            scope,
            records,
            free,
            retired: 0,
            stacks: StackPool::new(stacks),
        }
    }

    pub(crate) fn scope(&self) -> Scope {
        self.scope
    }

    pub(crate) fn vacant(&self) -> Result<UnitId, Error> {
        let slot = self.free.ok_or_else(|| {
            if self.retired == self.records.len() {
                Error::IdentityExhausted
            } else {
                Error::Capacity
            }
        })?;
        let record = &self.records[slot.index()];
        assert!(matches!(record.state, State::Vacant(_)));
        let generation = match record.generation {
            Some(previous) => previous.checked_add(1).expect("free record can issue"),
            None => NonZeroU64::MIN,
        };
        Ok(UnitId {
            scope: self.scope,
            slot,
            generation,
        })
    }

    /// Keep the previous generation in the private slot until publication.
    /// A cancelled candidate cannot be named by any public operation.
    pub(crate) fn reserve(
        &mut self,
        start: extern "C" fn(*const ()) -> !,
    ) -> Result<UnitReservation, Error> {
        let id = self.vacant()?;
        let State::Vacant(next) = self.records[id.slot()].state else {
            unreachable!("validated free record");
        };
        let stack = self.stacks.claim(start).ok_or(Error::Capacity)?;
        self.free = next;
        self.records[id.slot()].state = State::Reserved;
        Ok(UnitReservation { id, stack })
    }

    pub(crate) fn cancel_reserved(&mut self, reservation: UnitReservation) {
        let id = reservation.id;
        assert_eq!(id.scope, self.scope);
        let record = &mut self.records[id.slot()];
        assert!(matches!(record.state, State::Reserved));
        // The candidate never had a public execution or a Room admission.
        unsafe { self.stacks.release(reservation.stack) };
        record.state = State::Vacant(self.free);
        self.free = Some(id.slot);
    }

    /// The caller has revalidated the origin under this same Unit Turn.
    pub(crate) fn commit_reserved(
        &mut self,
        reservation: UnitReservation,
        binding: Binding,
        origin: Origin,
    ) -> UnitId {
        let UnitReservation { id, stack } = reservation;
        assert_eq!(id.scope, self.scope);
        assert!(matches!(self.records[id.slot()].state, State::Reserved));
        if let Some(supervisor) = origin.supervisor {
            self.records[supervisor.slot()].members.insert(id);
        }
        let record = &mut self.records[id.slot()];
        record.generation = Some(id.generation);
        record.state = State::Live(Bound {
            binding,
            stack,
            resume: None,
        });
        record.origin = origin;
        id
    }

    pub(crate) fn publish(
        &mut self,
        id: UnitId,
        binding: Binding,
        origin: Origin,
        start: extern "C" fn(*const ()) -> !,
    ) -> Result<(), (Binding, Error)> {
        if let Err(error) = self.check_origin(origin) {
            return Err((binding, error));
        }
        let reservation = match self.reserve(start) {
            Ok(reservation) => reservation,
            Err(error) => return Err((binding, error)),
        };
        assert_eq!(reservation.id, id);
        self.commit_reserved(reservation, binding, origin);
        Ok(())
    }

    pub(crate) fn check_origin(&mut self, origin: Origin) -> Result<(), Error> {
        if let Some(creator) = origin.creator {
            self.live(creator)?;
        }
        if let Some(supervisor) = origin.supervisor {
            let parent = self.record(supervisor)?;
            if !matches!(parent.state, State::Live(_)) {
                return Err(Error::NotLive);
            }
            if !parent.members.has_capacity() {
                return Err(Error::Capacity);
            }
        }
        Ok(())
    }

    pub(crate) fn members(
        &mut self,
        supervisor: UnitId,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        self.record(supervisor)?.members.page(after, output)
    }

    fn record(&mut self, id: UnitId) -> Result<&mut UnitRecord<Binding>, Error> {
        if self.scope != id.scope {
            return Err(Error::Gone);
        }
        let slot = self.records.get_mut(id.slot()).ok_or(Error::Gone)?;
        if slot.generation != Some(id.generation)
            || matches!(
                slot.state,
                State::Vacant(_) | State::Reserved | State::Retired
            )
        {
            return Err(Error::Gone);
        }
        Ok(slot)
    }

    pub(crate) fn lifecycle(&mut self, id: UnitId) -> Result<Lifecycle, Error> {
        Ok(match &mut self.record(id)?.state {
            State::Live(_) => Lifecycle::Live,
            State::Ending { .. } => Lifecycle::Ending,
            State::Ended(end) => Lifecycle::Ended(*end),
            State::Vacant(_) | State::Reserved | State::Retired => unreachable!(),
        })
    }

    pub(crate) fn binding(&mut self, id: UnitId) -> Result<Option<&Binding>, Error> {
        Ok(match &mut self.record(id)?.state {
            State::Live(bound) | State::Ending { binding: bound, .. } => Some(&bound.binding),
            State::Ended(_) => None,
            State::Vacant(_) | State::Reserved | State::Retired => unreachable!(),
        })
    }

    #[cfg(target_arch = "riscv64")]
    pub(crate) fn ending_binding_mut(&mut self, id: UnitId) -> Result<&mut Binding, Error> {
        match &mut self.record(id)?.state {
            State::Ending { binding, .. } => Ok(&mut binding.binding),
            _ => Err(Error::NotEnding),
        }
    }
    #[cfg(target_arch = "riscv64")]
    pub(crate) fn live_binding_mut(&mut self, id: UnitId) -> Result<&mut Binding, Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok(&mut bound.binding),
            _ => Err(Error::NotLive),
        }
    }
    pub(crate) fn live(&mut self, id: UnitId) -> Result<(&Binding, &'static Continuation), Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok((&bound.binding, bound.stack.context())),
            _ => Err(Error::NotLive),
        }
    }

    fn resume(&mut self, id: UnitId) -> Result<&mut Option<Resume>, Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok(&mut bound.resume),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn retain_stack(&mut self, id: UnitId) -> Result<(), Error> {
        self.resume(id)?.get_or_insert(Resume::Stack);
        Ok(())
    }

    pub(crate) fn needs_resume(&mut self, id: UnitId) -> Result<bool, Error> {
        Ok(matches!(&self.record(id)?.state, State::Live(bound) if bound.resume.is_some()))
    }

    pub(crate) fn check_tick_result_slot(&mut self, id: UnitId) -> Result<(), Error> {
        if matches!(self.resume(id)?, Some(Resume::Tick(..) | Resume::Unit(..))) {
            return Err(Error::WaitResult);
        }
        Ok(())
    }

    /// The settlement owner checked the live destination and its empty result
    /// slot under this same Turn before committing the Room transition.
    pub(crate) fn set_tick_result(&mut self, id: UnitId, wait: TickWaitId, outcome: TickOutcome) {
        let resume = self.resume(id).expect("validated live continuation");
        assert!(!matches!(resume, Some(Resume::Tick(..) | Resume::Unit(..))));
        *resume = Some(Resume::Tick(wait, outcome));
    }

    pub(crate) fn take_tick_result(
        &mut self,
        id: UnitId,
        wait: TickWaitId,
    ) -> Result<TickOutcome, Error> {
        let resume = self.resume(id)?;
        match *resume {
            Some(Resume::Tick(original, outcome)) if original == wait => {
                *resume = Some(Resume::Stack);
                Ok(outcome)
            }
            _ => Err(Error::WaitResult),
        }
    }

    pub(crate) fn set_unit_result(
        &mut self,
        id: UnitId,
        wait: UnitWaitId,
        outcome: UnitWaitOutcome,
    ) {
        let resume = self.resume(id).expect("validated live continuation");
        assert!(!matches!(resume, Some(Resume::Tick(..) | Resume::Unit(..))));
        *resume = Some(Resume::Unit(wait, outcome));
    }

    pub(crate) fn take_unit_result(
        &mut self,
        id: UnitId,
        wait: UnitWaitId,
    ) -> Result<UnitWaitOutcome, Error> {
        let resume = self.resume(id)?;
        let Some(Resume::Unit(original, outcome)) = *resume else {
            return Err(Error::WaitResult);
        };
        if original != wait {
            return Err(Error::WaitResult);
        }
        *resume = Some(Resume::Stack);
        Ok(outcome)
    }

    pub(crate) fn unit_observation(
        &mut self,
        id: UnitId,
    ) -> Result<Option<UnitObservation>, Error> {
        Ok(self.record(id)?.inspection.observation)
    }

    pub(crate) fn set_unit_observation(
        &mut self,
        id: UnitId,
        observation: Option<UnitObservation>,
    ) -> Result<(), Error> {
        let slot = &mut self.record(id)?.inspection.observation;
        if slot.is_some() == observation.is_some() {
            return Err(Error::WaitResult);
        }
        *slot = observation;
        Ok(())
    }

    pub(crate) fn begin_end(&mut self, id: UnitId, end: End) -> Result<(), Error> {
        let state = &mut self.record(id)?.state;
        match state {
            State::Live(_) => {}
            State::Ending { end: accepted, .. } | State::Ended(accepted) if *accepted == end => {
                return Ok(());
            }
            _ => return Err(Error::NotLive),
        }
        let State::Live(binding) = core::mem::replace(state, State::Vacant(None)) else {
            unreachable!()
        };
        *state = State::Ending { end, binding };
        Ok(())
    }

    /// # Safety
    ///
    /// The caller holds the protection that proves Room has released the
    /// admission and Metal no longer holds any use of the continuation.
    pub(crate) unsafe fn finish_end(&mut self, id: UnitId) -> Result<Option<Binding>, Error> {
        let record = self.record(id)?;
        let supervisor = record.origin.supervisor;
        let state = &mut record.state;
        let end = match state {
            State::Ending { end, .. } => *end,
            State::Ended(_) => return Ok(None),
            _ => return Err(Error::NotEnding),
        };
        let State::Ending { binding, .. } = core::mem::replace(state, State::Ended(end)) else {
            unreachable!()
        };
        // Clear and return the continuation before the protected End can be read.
        unsafe { self.stacks.release(binding.stack) };
        if let Some(supervisor) = supervisor {
            let parent = self
                .record(supervisor)
                .expect("original supervisor retained by edge");
            parent.members.remove(id);
        }
        Ok(Some(binding.binding))
    }

    pub(crate) fn reap(&mut self, id: UnitId) -> Result<End, Error> {
        let free = self.free;
        let record = self.record(id)?;
        let State::Ended(end) = record.state else {
            return Err(Error::NotEnded);
        };
        if record.members.first().is_some() {
            return Err(Error::MembersRemaining);
        }
        if record.inspection.retained() {
            return Err(Error::Inspected);
        }
        if id.generation.get() == u64::MAX {
            record.state = State::Retired;
            self.retired += 1;
        } else {
            record.state = State::Vacant(free);
            self.free = Some(id.slot);
        }
        Ok(end)
    }
}
