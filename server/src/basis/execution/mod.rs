//! Coordinates the existing cooperative Unit, Room and machine handoff.

use core::{marker::PhantomData, num::NonZeroUsize, ops::Range};

mod cage;
mod fund;
mod segment;
pub use cage::CageSource;
pub(crate) use cage::CapturedCageSource;
pub use fund::{
    ChargeSettlement, Fund, FundConfig, FundError, FundEstablishFailure, PeriodKey, PeriodRecord,
    PeriodSettlement,
};

use crate::{
    basis::{
        cage::{CageBinding, CageRef, Error as CageError},
        flat,
        nest::{self, Binding as NestBinding, LocalNest, NestId, NestRef},
        pend,
        room::{
            self, AdmissionId, Admissions, IdleObservation, LeaveDestination, Occupancy,
            Participants, Processors, Queue, Room,
        },
        sign::{Deadlines, Sign},
        unit::{self, End, Lifecycle, Stacks, UnitId, UnitRecord, Units},
    },
    metal::{
        chrono::treaty::Deadline,
        interrupt::treaty::{Reminder, ReminderError, ReminderProgress, TimerReceipt},
        processor::treaty::{
            self, Dispatcher, Dispatchers, LeaveReceipt, LocalExecution, Major, ProcessorId,
            Terminal,
        },
        sync::treaty::{TurnAcquireError, TurnLock, TurnMode, TurnWorkspace, turn_capacity},
    },
};

type Entry = fn(&mut Current) -> u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    UnitNotLive,
    UnitNotEnding,
    UnitNotEnded,
    Protection,
    Timing,
    State,
    Unsupported,
    Cage(CageError),
    Flat(flat::Error),
    Nest(nest::Error),
    Pend(pend::Error),
    Budget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeadlineProgress {
    Idle,
    Armed,
    /// The original receiver must accept the expired comparator's interrupt.
    AwaitInterrupt,
    Recheck,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeadlineError<T> {
    Execution(Error),
    Timer(T),
}

impl From<CageError> for Error {
    fn from(error: CageError) -> Self {
        Self::Cage(error)
    }
}

impl From<flat::Error> for Error {
    fn from(error: flat::Error) -> Self {
        Self::Flat(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<nest::Error> for Error {
    fn from(error: nest::Error) -> Self {
        Self::Nest(error)
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Capacity => Self::Capacity,
            unit::Error::IdentityExhausted => Self::IdentityExhausted,
            unit::Error::Gone => Self::Gone,
            unit::Error::NotLive => Self::UnitNotLive,
            unit::Error::NotEnding => Self::UnitNotEnding,
            unit::Error::NotEnded => Self::UnitNotEnded,
        }
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Busy => Self::Busy,
            room::Error::Capacity => Self::Capacity,
            room::Error::Gone => Self::Gone,
            room::Error::State => Self::State,
            room::Error::Unsupported => Self::Unsupported,
            room::Error::Budget => Self::Budget,
            room::Error::Timing => Self::Timing,
        }
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Capacity,
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Protection,
        }
    }
}

impl From<treaty::DispatchError> for Error {
    fn from(error: treaty::DispatchError) -> Self {
        match error {
            treaty::DispatchError::Bound => Self::Busy,
            treaty::DispatchError::Capacity => Self::Capacity,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstablishError {
    WrongProcessor,
    Unsupported,
    Storage,
}

/// The original handoff and independent supplies, returned before ownership.
pub struct EstablishFailure<const ADMISSIONS: usize, const PARTICIPANTS: usize> {
    pub major: Major,
    pub terminal: Terminal,
    pub stacks: &'static mut Stacks,
    pub records: &'static mut [UnitRecord<KernelBinding>],
    pub admissions: &'static mut Admissions<ADMISSIONS>,
    pub participants: &'static mut Participants<PARTICIPANTS>,
    pub dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
    pub reason: EstablishError,
}

/// The trusted cooperative Unit entry and its actual placement constraint.
pub struct KernelBinding {
    entry: Entry,
    affinity: Option<ProcessorId>,
    queue: Queue,
    nest: Option<NestRef>,
    cage: Option<CageBinding>,
    span: Option<(usize, usize)>,
    extension: Option<treaty::extension::Lease>,
}

/// The trusted runtime entry and its input in permanent storage.
pub struct RuntimeEntry<T: 'static> {
    entry: fn(&'static T) -> !,
    input: T,
}

impl<T: 'static> RuntimeEntry<T> {
    pub const fn new(entry: fn(&'static T) -> !, input: T) -> Self {
        Self { entry, input }
    }

    extern "C" fn enter(argument: *const ()) -> ! {
        // The only caller transfers a static reference to this original entry.
        let runtime = unsafe { &*argument.cast::<Self>() };
        (runtime.entry)(&runtime.input)
    }
}

/// The native entry and stop profile the trusted platform supplies to the Room.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum KernelProfile {
    Direct,
    LocalNest,
}

/// Cooperative coordination of Unit and Room across participating Executors.
pub struct Execution {
    terminal: Terminal,
    profile: KernelProfile,
    units: TurnLock<Units<KernelBinding>>,
    room: TurnLock<Room>,
    dispatchers: &'static [Dispatcher<Occupancy>],
}

impl Execution {
    /// Consume the original native major relation. Each Executor participates
    /// after its own Attach. The supplies remain independent and resident.
    pub fn new<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
        major: Major,
        terminal: Terminal,
        profile: KernelProfile,
        stacks: &'static mut Stacks,
        records: &'static mut [UnitRecord<KernelBinding>],
        admissions: &'static mut Admissions<ADMISSIONS>,
        participants: &'static mut Participants<PARTICIPANTS>,
        dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
    ) -> Result<Self, EstablishFailure<ADMISSIONS, PARTICIPANTS>> {
        let reason = if !major.is_current() {
            Some(EstablishError::WrongProcessor)
        } else if !treaty::cooperative_ready() {
            Some(EstablishError::Unsupported)
        } else if !Units::accepts(records) || !admissions.accepts() || !participants.accepts() {
            Some(EstablishError::Storage)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(EstablishFailure {
                major,
                terminal,
                stacks,
                records,
                admissions,
                participants,
                dispatchers,
                reason,
            });
        }
        let units = Units::new(stacks, records);
        let room = Room::new(units.scope(), admissions, participants);
        Ok(Self {
            terminal,
            profile,
            units: TurnLock::new(units),
            room: TurnLock::new(room),
            dispatchers: dispatchers.records(),
        })
    }

    fn with_unit_room<R>(
        &self,
        operation: impl FnOnce(&mut Units<KernelBinding>, &mut Room) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.units).expect("Unit owner");
        plan.insert(&self.room).expect("Room owner");
        // Returning from a Unit must be able to commit its terminal leave
        // under contention. Queue in canonical order before changing either owner.
        plan.acquire(TurnMode::Slow, |held| {
            let (units, room) = held
                .access_pair(&self.units, &self.room)
                .expect("complete Unit and Room plan");
            operation(units, room)
        })?
    }

    fn local(&self) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
        treaty::try_current_processor().ok_or(Error::Protection)?;
        treaty::current(self.dispatchers).ok_or(Error::Unsupported)
    }

    /// Attach the current Executor from its permanent dispatcher stack.
    pub fn attach(&self) -> Result<(), Error> {
        if !treaty::cooperative_ready() {
            return Err(Error::Unsupported);
        }
        let (id, local) = self.local()?;
        if !treaty::can_switch() {
            return Err(Error::Protection);
        }
        if !local.on_dispatcher_stack() {
            return Err(Error::Protection);
        }
        let required = if self.profile == KernelProfile::LocalNest {
            3
        } else {
            2
        };
        if turn_capacity().ok_or(Error::Protection)? < required {
            return Err(Error::Capacity);
        }
        self.room.acquire(|room| room.attach(id))??;
        Ok(())
    }

    /// Construct a dormant Kernel Unit. Its entry's return value is its End.
    ///
    /// # Safety
    ///
    /// The caller supplies a trusted supervisor entry whose compiler and
    /// callees fit the 16 KiB stack, preserve the established translation and trap
    /// configuration, processor-local registers, and the selected backend's
    /// interrupt and extension restrictions. Any local borrow must allow suspension at
    /// `yield_now`. The Unit stays on the constructing processor.
    pub unsafe fn create(&self, entry: Entry) -> Result<UnitId, Error> {
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        self.create_unit(entry, Some(processor), None, None)
    }

    /// Construct a Unit eligible to resume on any attached compatible processor.
    ///
    /// # Safety
    ///
    /// The entry must satisfy `create` except for affinity. Every live value
    /// at Yield must allow transfer to another processor. The entry must release
    /// processor-local borrows and protection before Yield and reacquire local state
    /// on the destination processor.
    pub unsafe fn create_migratable(&self, entry: Entry) -> Result<UnitId, Error> {
        self.create_unit(entry, None, None, None)
    }

    /// Bind a new trusted Kernel Unit to this exact live Cage.
    ///
    /// # Safety
    /// The entry must satisfy the requirements of `create`. The supplied
    /// space must have been appointed by the trusted constructor.
    pub unsafe fn create_in_cage(&self, entry: Entry, space: CageRef) -> Result<UnitId, Error> {
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        self.create_unit(entry, Some(processor), Some(space), None)
    }

    /// Publish a fixed-local Unit bound to this original installed Nest.
    ///
    /// # Safety
    /// The entry satisfies `create`, and the caller appoints the exact live Nest
    /// and any Cage for this Unit. The trusted native continuation must preserve
    /// the original installed Nest until the Unit leaves.
    pub unsafe fn create_local(
        &self,
        entry: Entry,
        nest: &LocalNest<'_, '_>,
        cage: Option<CageRef>,
    ) -> Result<UnitId, Error> {
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        self.create_unit(entry, Some(processor), cage, Some(nest.binding()))
    }

    fn create_unit(
        &self,
        entry: Entry,
        affinity: Option<ProcessorId>,
        space: Option<CageRef>,
        nest: Option<NestBinding>,
    ) -> Result<UnitId, Error> {
        self.publish_unit_with_space(
            KernelBinding {
                entry,
                affinity,
                queue: Queue::Ordinary,
                nest: None,
                cage: None,
                span: None,
                extension: None,
            },
            space,
            nest,
        )
    }

    fn publish_unit(&self, binding: KernelBinding) -> Result<UnitId, Error> {
        self.publish_unit_with_space(binding, None, None)
    }

    fn publish_unit_with_space(
        &self,
        mut binding: KernelBinding,
        space: Option<CageRef>,
        nest: Option<NestBinding>,
    ) -> Result<UnitId, Error> {
        if nest.is_some() != (self.profile == KernelProfile::LocalNest) {
            return Err(Error::Unsupported);
        }
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.units).expect("Unit owner");
        if let Some(nest) = nest {
            plan.insert(nest.state()).expect("original Nest owner");
        }
        if let Some(space) = space {
            space.plan(&mut plan);
        }
        plan.acquire(TurnMode::Slow, |held| {
            let unit = held.access(&self.units).expect("Unit owner").vacant()?;
            if let Some(nest) = nest {
                let affinity = binding.affinity.ok_or(Error::Unsupported)?;
                binding.nest = Some(
                    held.access(nest.state())
                        .expect("original Nest owner")
                        .retain(nest, affinity.get())?,
                );
            }
            let result = (|| {
                if let Some(space) = space {
                    binding.cage = Some(space.bind(held)?);
                }
                if let Err((binding, error)) = held
                    .access(&self.units)
                    .expect("Unit owner")
                    .publish(unit, binding, start)
                {
                    if let Some(space) = binding.cage {
                        space.release(held);
                    }
                    return Err(error.into());
                }
                Ok(unit)
            })();
            if result.is_err()
                && let Some(nest) = nest
            {
                held.access(nest.state())
                    .expect("original Nest owner")
                    .release(nest.id())
                    .expect("original unpublished Nest reference");
            }
            result
        })?
    }

    /// The exact execution relation while the Unit is recoverable, including Ending.
    pub fn unit_nest(&self, unit: UnitId) -> Result<Option<NestId>, Error> {
        self.units.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.nest.as_ref().map(NestRef::id)))
        })?
    }

    /// Observe the space while the original execution binding is retained.
    pub fn unit_cage(&self, unit: UnitId) -> Result<Option<CageRef>, Error> {
        self.units.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.cage.as_ref().map(CageBinding::reference)))
        })?
    }

    pub fn submit(&self, unit: UnitId) -> Result<AdmissionId, Error> {
        self.with_unit_room(|units, room| {
            let binding = units.live(unit)?.0;
            let processors = match (&binding.extension, binding.affinity) {
                (Some(lease), _) => {
                    let (original, peer) = lease.supply().processors();
                    Processors::Qualified(original, peer)
                }
                (None, Some(original)) => Processors::Qualified(original, None),
                (None, None) => Processors::Any,
            };
            room.submit(unit, processors, binding.queue)
                .map_err(Error::from)
        })
    }

    /// Select cancellation for a Unit that has never been admitted to Room.
    /// A successful submission wins against this operation. After a
    /// cancellation, use `finish_end` and `reap` to release the slot.
    pub fn stop_dormant(&self, unit: UnitId) -> Result<(), Error> {
        self.with_unit_room(|units, room| {
            if room.admitted(unit) {
                return Err(Error::Busy);
            }
            units.begin_end(unit, End::Cancelled).map_err(Error::from)
        })
    }

    /// Transfer once to the current Executor's resident 32 KiB dispatcher stack.
    /// The entry can then attach this Executor to Room. Success never returns.
    ///
    /// # Safety
    /// The trusted dispatch loop and its callees must fit the supplied stack
    /// and preserve the native profile and local entry. Before switching,
    /// settle or transfer all obligations of the abandoned frames. The owner
    /// of the boot material must establish its independent retirement evidence.
    pub unsafe fn run<T>(&'static self, entry: &'static RuntimeEntry<T>) -> Result<!, Error> {
        treaty::try_current_processor().ok_or(Error::Protection)?;
        if !treaty::cooperative_ready() {
            return Err(Error::Unsupported);
        }
        if !treaty::can_switch() {
            return Err(Error::Protection);
        }
        unsafe {
            treaty::start_dispatcher(
                self.dispatchers,
                RuntimeEntry::<T>::enter,
                core::ptr::from_ref(entry).cast(),
            )
        }
        .map_err(Error::from)
    }

    fn dispatcher(&self) -> Result<(ProcessorId, LocalExecution<'_, Occupancy>), Error> {
        let (id, local) = self.local()?;
        if !treaty::cooperative_ready() {
            return Err(Error::Unsupported);
        }
        if !treaty::can_switch() {
            return Err(Error::Protection);
        }
        if !local.on_dispatcher_stack() {
            return Err(if local.running().is_some() {
                Error::Busy
            } else {
                Error::Protection
            });
        }
        Ok((id, local))
    }

    /// Observe an attached dispatcher's empty compatible queue in ordinary execution.
    /// The later hardware wait can check the observation without retaining a Turn.
    /// The caller supplies valid wake coverage for subsequent Ready publications.
    pub fn observe_idle(&self) -> Result<Option<IdleObservation>, Error> {
        let (processor, _) = self.dispatcher()?;
        self.room
            .acquire(|room| room.observe_idle(processor))?
            .map_err(Error::from)
    }

    /// Progress local pure-deadline waits and adjust their dedicated comparator.
    ///
    /// The dispatcher owns this timer for Sign and must arrange a native wake
    /// path while armed. Retry Recheck and retained timer effects before
    /// sleeping. AwaitInterrupt leaves the original comparator asserted
    /// for its native receiver, which must accept and finish that claim
    /// before the next comparison can be committed.
    ///
    /// # Safety
    /// The supplied comparator is dedicated to this Sign, is in the same
    /// local clock domain, and has no stop or wake obligations outside it.
    /// Reuse its original receiver through any unsettled native effects.
    /// Keep its interrupt handler from borrowing the comparator during this
    /// ordinary exclusive access.
    pub unsafe fn service_deadlines<T: Reminder, const N: usize>(
        &self,
        sign: &Sign<'_, N, Occupancy>,
        timer: &mut T,
        budget: NonZeroUsize,
    ) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
        let (processor, _) = self.dispatcher().map_err(DeadlineError::Execution)?;
        if processor.get() != sign.clock.processor() {
            return Err(DeadlineError::Execution(Error::Timing));
        }

        let (next, due) = self
            .settle_deadlines(sign, budget.get().min(N))
            .map_err(DeadlineError::Execution)?;
        Self::program_deadlines(sign, timer, next, due)
    }

    fn program_deadlines<T: Reminder + ?Sized, const N: usize>(
        sign: &Sign<'_, N, Occupancy>,
        timer: &mut T,
        next: Option<u64>,
        due: bool,
    ) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
        // A remaining Due entry requires ordinary progress before a new
        // request. A live physical expiry still owns its actual reception.
        let next = if due {
            None
        } else {
            next.map(|count| sign.clock.deadline(count))
        };
        let progress = timer
            .recheck(sign.clock, next)
            .map_err(|error| match error {
                ReminderError::Timing => DeadlineError::Execution(Error::Timing),
                ReminderError::Timer(error) => DeadlineError::Timer(error),
            })?;
        Ok(match progress {
            ReminderProgress::AwaitInterrupt => DeadlineProgress::AwaitInterrupt,
            ReminderProgress::Recheck => DeadlineProgress::Recheck,
            _ if due => DeadlineProgress::Recheck,
            ReminderProgress::Idle => DeadlineProgress::Idle,
            ReminderProgress::Armed => DeadlineProgress::Armed,
        })
    }

    fn settle_deadlines<const N: usize>(
        &self,
        sign: &Sign<'_, N, Occupancy>,
        budget: usize,
    ) -> Result<(Option<u64>, bool), Error> {
        self.with_room_sign(sign, |room, deadlines| {
            let lower = sign.clock.sample().ok_or(Error::Timing)?.count();
            deadlines.discover_due(lower, budget);
            for _ in 0..budget {
                let Some((tock, occupancy, _)) = deadlines.due() else {
                    break;
                };
                match room.settle_timeout(occupancy, tock) {
                    Ok(()) => deadlines
                        .retire_due(tock, occupancy)
                        .expect("observed exact Due"),
                    Err(room::Error::Busy) => deadlines
                        .rotate_due(tock, occupancy)
                        .expect("observed exact Due"),
                    Err(error) => return Err(error.into()),
                }
            }
            Ok((deadlines.earliest(), deadlines.due().is_some()))
        })
    }

    fn with_room_sign<const N: usize, R>(
        &self,
        sign: &Sign<'_, N, Occupancy>,
        operation: impl FnOnce(&mut Room, &mut Deadlines<Occupancy, N>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.room).expect("Room owner");
        plan.insert(&sign.deadlines).expect("Sign owner");
        plan.acquire(TurnMode::Slow, |held| {
            let (room, deadlines) = held
                .access_pair(&self.room, &sign.deadlines)
                .expect("complete Room and Sign plan");
            operation(room, deadlines)
        })?
    }

    fn wait_until<const N: usize>(
        &self,
        unit: UnitId,
        sign: &Sign<'_, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        let (processor, local) = self.local()?;
        if !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Protection);
        }
        if processor.get() != sign.clock.processor() {
            return Err(Error::Timing);
        }
        let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
        if count == u64::MAX {
            return Err(Error::Timing);
        }
        let occupancy = local
            .running()
            .filter(|active| active.unit() == unit)
            .ok_or(Error::Gone)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.units).expect("Unit owner");
        plan.insert(&self.room).expect("Room owner");
        plan.insert(&sign.deadlines).expect("Sign owner");
        let context = plan.acquire(TurnMode::Slow, |held| {
            let units = held.access(&self.units).expect("Unit protection");
            let (binding, context) = units.live(unit)?;
            if binding.affinity != Some(processor) {
                return Err(Error::Unsupported);
            }
            let (room, deadlines) = held
                .access_pair(&self.room, &sign.deadlines)
                .expect("Room and Sign protection");
            room.check_occupied(occupancy)?;
            if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
                return Ok(None);
            }
            let tock = deadlines
                .arm(occupancy, count)
                .map_err(|_| Error::Capacity)?;
            if let Err(error) = room.request_leave(occupancy, LeaveDestination::Wait(tock)) {
                deadlines.unarm(tock, occupancy).expect("just armed Tock");
                return Err(error.into());
            }
            Ok(Some(context))
        })??;
        if let Some(context) = context {
            // Resume only after the original receipt and timeout have settled.
            unsafe { local.leave(occupancy, context) };
        }
        Ok(())
    }

    /// Run one ready Unit until it yields or returns on its own stack.
    /// The original admission remains occupied until `vacate`.
    pub fn enter(&'static self) -> Result<Option<Occupancy>, Error> {
        let (id, local) = self.dispatcher()?;
        let Some((unit, nest)) = self.with_unit_room(|units, room| {
            let Some(unit) = room.candidate(id)? else {
                return Ok(None);
            };
            let (binding, _) = units.live(unit)?;
            Ok(Some((unit, binding.nest.as_ref().map(NestRef::binding))))
        })?
        else {
            return Ok(None);
        };
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.units).expect("Unit owner");
        plan.insert(&self.room).expect("Room owner");
        if let Some(nest) = nest {
            plan.insert(nest.state()).expect("original Nest owner");
        }
        let (occupancy, context, entry, segment) = plan.acquire(TurnMode::Slow, |held| {
            if let Some(nest) = nest {
                nest.check_current(held)?;
            }
            let (units, room) = held
                .access_pair(&self.units, &self.room)
                .expect("original owners");
            if room.candidate(id)? != Some(unit) {
                return Err(Error::Busy);
            }
            let (binding, context) = units.live(unit)?;
            if binding.nest.as_ref().map(NestRef::id) != nest.map(NestBinding::id) {
                return Err(Error::State);
            }
            if unsafe { context.suspended() }
                || binding.extension.as_ref().is_some_and(|lease| {
                    let supply = lease.supply();
                    supply.recovery().is_some() || !supply.permits(id)
                })
            {
                return Err(Error::Unsupported);
            }
            let entry = binding.entry;
            Ok((
                room.occupy(id, unit)?,
                context,
                entry,
                binding.extension.is_some(),
            ))
        })??;
        let start = Start {
            execution: self,
            entry,
            fund: None,
            segment,
        };
        // Room retains this exact occupancy until this processor completes the
        // leave. The initial continuation copies Start before it can suspend.
        unsafe { local.enter(occupancy, context, (&raw const start).cast()) };
        Ok(Some(occupancy))
    }

    /// Enter one fixed-local ordinary Unit with a recoverable native span.
    /// An existing interrupted frame must qualify for this same processor
    /// and span. The original dispatcher still settles the exact Leave.
    ///
    /// # Safety
    /// The dispatcher owns and has confirmed actual interrupt/stop coverage
    /// before entry, and its receiver retains all native effects. The Unit
    /// may be suspended at every reachable PC in this span without leaving
    /// invalid borrows, guards or machine controls. The retained stack,
    /// mapping and native profile stay valid until its final departure.
    /// A native segment additionally requires its original exact supplied
    /// recovery span. This operation does not certify timing bounds or admit a Fund.
    pub unsafe fn enter_recoverable(
        &'static self,
        span: Range<usize>,
    ) -> Result<Option<Occupancy>, Error> {
        unsafe { self.enter_with_stop(span, false) }
    }

    /// Run a fixed-local native segment whose original timer can end it.
    /// After an accepted stop the original Unit leaves without a continuation.
    ///
    /// # Safety
    /// In addition to `enter_recoverable`, every dynamic execution in this
    /// exact segment span permits abandoning the whole Unit stack. No part
    /// of the entry or body may leave live external borrows, guards or any
    /// other cleanup obligation pending there. Keep the original receiver
    /// and the segment's full native image qualified until the leave.
    pub unsafe fn enter_discardable_segment(
        &'static self,
        span: Range<usize>,
    ) -> Result<Option<Occupancy>, Error> {
        unsafe { self.enter_with_stop(span, true) }
    }

    unsafe fn enter_with_stop(
        &'static self,
        span: Range<usize>,
        discard: bool,
    ) -> Result<Option<Occupancy>, Error> {
        let (id, local) = self.dispatcher()?;
        if self.profile == KernelProfile::LocalNest || span.is_empty() {
            return Err(Error::Unsupported);
        }
        let Some((occupancy, context, entry, segment)) = self.with_unit_room(|units, room| {
            let Some(unit) = room.candidate(id)? else {
                return Ok(None);
            };
            let (binding, context) = units.live(unit)?;
            let segment = binding.extension.as_ref().map(|lease| lease.supply());
            if segment.is_some_and(|supply| supply.recovery() != Some((span.start, span.end)))
                || (discard && (segment.is_none() || unsafe { context.suspended() }))
                || binding.affinity != Some(id)
                || !unsafe { local.permits_recovery(context, &span) }
            {
                return Err(Error::Unsupported);
            }
            Ok(Some((
                room.occupy_recoverable(id, unit)?,
                context,
                binding.entry,
                segment.is_some(),
            )))
        })?
        else {
            return Ok(None);
        };
        let start = Start {
            execution: self,
            entry,
            fund: None,
            segment,
        };
        unsafe {
            if discard {
                local.enter_discardable(occupancy, context, (&raw const start).cast(), span);
            } else {
                local.enter_recoverable(occupancy, context, (&raw const start).cast(), span);
            }
        }
        Ok(Some(occupancy))
    }

    pub fn pending_leave(&self) -> Result<Option<Occupancy>, Error> {
        Ok(self.local()?.1.stopped().map(LeaveReceipt::occupancy))
    }

    /// Select the dispatcher as the return target of the accepted local timer.
    /// The IRQ handler retains any unfinished native acknowledgement. A stale
    /// occupancy, unaccepted interrupt or instruction outside the allowed span
    /// leaves the original Unit frame unchanged. Only the resumed dispatcher
    /// can publish the corresponding Leave receipt.
    pub fn request_stop(
        &self,
        receipt: TimerReceipt<'_>,
        occupancy: Occupancy,
    ) -> Result<(), Error> {
        let local =
            treaty::current_in_interrupt(self.dispatchers, &receipt).ok_or(Error::Protection)?;
        if local.running() != Some(occupancy) {
            return Err(Error::Gone);
        }
        local
            .request_stop(occupancy, receipt)
            .then_some(())
            .ok_or(Error::Unsupported)
    }

    pub fn vacate(&self, occupancy: Occupancy) -> Result<(), Error> {
        let (_, local) = self.local()?;
        if let Some(receipt) = local
            .stopped()
            .filter(|receipt| receipt.occupancy() == occupancy && receipt.discarded())
        {
            return self.with_unit_room(|units, room| {
                room.check_unfunded(occupancy)?;
                units.live(occupancy.unit())?;
                // The terminal machine return has already left the discarded
                // stack. In the same Turn, close the Unit and its original
                // admission so there is no later entry to that continuation.
                room.request_leave(occupancy, LeaveDestination::Release)?;
                units
                    .begin_end(occupancy.unit(), End::Cancelled)
                    .expect("original live Unit");
                room.vacate(receipt).expect("original terminal departure");
                local.settle(receipt);
                Ok(())
            });
        }
        self.room.acquire(|room| {
            room.check_unfunded(occupancy)?;
            let receipt = local
                .stopped()
                .filter(|receipt| receipt.occupancy() == occupancy)
                .ok_or(Error::Busy)?;
            if receipt.suspended() {
                room.request_leave(occupancy, LeaveDestination::Ready)?;
            }
            room.vacate(receipt)?;
            local.settle(receipt);
            Ok(())
        })?
    }

    pub fn lifecycle(&self, unit: UnitId) -> Result<Lifecycle, Error> {
        self.units
            .acquire(|units| units.lifecycle(unit))?
            .map_err(Error::from)
    }

    pub fn finish_end(&self, unit: UnitId) -> Result<(), Error> {
        let (nest, space) = self.units.acquire(|units| {
            Ok::<_, unit::Error>(units.binding(unit)?.map_or((None, None), |binding| {
                (
                    binding.nest.as_ref().map(NestRef::binding),
                    binding.cage.as_ref().map(CageBinding::reference),
                )
            }))
        })??;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.units).expect("Unit owner");
        plan.insert(&self.room).expect("Room owner");
        if let Some(nest) = nest {
            plan.insert(nest.state()).expect("original Nest owner");
        }
        if let Some(space) = space {
            space.plan(&mut plan);
        }
        plan.acquire(TurnMode::Slow, |held| {
            let (units, room) = held
                .access_pair(&self.units, &self.room)
                .expect("original owners");
            units.lifecycle(unit)?;
            if room.admitted(unit) {
                return Err(Error::Busy);
            }
            // The same joint commit publishes Ended, returns the native
            // continuation, and releases its one recoverable NestRef.
            let binding = unsafe { units.finish_end(unit) }?;
            if let Some(binding) = binding {
                if let Some(reference) = binding.nest {
                    let nest = nest.expect("bound Unit retains its original Nest");
                    assert_eq!(reference.id(), nest.id());
                    held.access(nest.state())
                        .expect("original Nest protection")
                        .release(reference.id())
                        .expect("original retained reference");
                }
                if let Some(binding) = binding.cage {
                    assert!(Some(binding.reference()) == space);
                    binding.release(held);
                }
            }
            Ok(())
        })?
    }

    pub fn reap(&self, unit: UnitId) -> Result<End, Error> {
        self.units
            .acquire(|units| units.reap(unit))?
            .map_err(Error::from)
    }

    fn leave(&self, unit: UnitId, end: Option<u64>) -> Result<(), Error> {
        let (_, local) = self.local()?;
        if !treaty::cooperative_ready() {
            return Err(Error::Unsupported);
        }
        if !treaty::can_switch() {
            return Err(Error::Protection);
        }
        let occupancy = local
            .running()
            .filter(|active| active.unit() == unit)
            .ok_or(Error::Gone)?;
        let context = self.with_unit_room(|units, room| {
            let (_, context) = units.live(unit)?;
            let destination = if end.is_some() {
                LeaveDestination::Release
            } else {
                LeaveDestination::Ready
            };
            room.request_leave(occupancy, destination)?;
            if let Some(value) = end {
                units
                    .begin_end(unit, End::Returned { value })
                    .expect("validated live Unit");
            }
            Ok(context)
        })?;
        // Local protection is settled before transfer. On migration the returning call
        // finishes without accessing the original processor's local state.
        unsafe { local.leave(occupancy, context) };
        Ok(())
    }

    fn end(&self, unit: UnitId, value: u64) -> Result<!, Error> {
        self.leave(unit, Some(value))?;
        self.terminal.reject(format_args!(
            "FAIL Limen execution: terminal continuation resumed\n"
        ))
    }
}

/// The currently running trusted Unit, scoped to its entry and continuation.
pub struct Current {
    execution: &'static Execution,
    unit: UnitId,
    local: PhantomData<*mut ()>,
    fund: Option<&'static Fund<'static>>,
    segment: bool,
}

/// One observed local occupancy on the original dispatcher. An ordinary
/// continuation acquires it again on each use, including after Yield.
struct Running<'current> {
    local: LocalExecution<'static, Occupancy>,
    current: PhantomData<&'current Current>,
    occupancy: Occupancy,
}

impl Current {
    fn running(&self) -> Result<Running<'_>, Error> {
        let (processor, local) = self.execution.local()?;
        let occupancy = local
            .running()
            .filter(|active| active.unit() == self.unit && active.processor() == processor.get())
            .ok_or(Error::Gone)?;
        Ok(Running {
            local,
            occupancy,
            current: PhantomData,
        })
    }

    pub fn id(&self) -> UnitId {
        self.unit
    }

    pub fn cage(&self) -> Result<Option<CageRef>, Error> {
        self.occupancy()?;
        self.execution.units.acquire(|units| {
            let (binding, _) = units.live(self.unit)?;
            Ok(binding.cage.as_ref().map(CageBinding::reference))
        })?
    }

    /// Observe the exact current dispatch, not the previous suspended one.
    pub fn occupancy(&self) -> Result<Occupancy, Error> {
        Ok(self.running()?.occupancy)
    }

    /// The hardware identity of the processor executing this continuation.
    pub fn processor(&self) -> usize {
        treaty::try_current_processor()
            .expect("ordinary processor entry")
            .get()
    }

    /// Allow the original accepted local timer to stop this dispatch while
    /// executing in the half-open native instruction span. A native return
    /// outside the span preserves the current Unit; the caller still owns
    /// ordinary progress and any unsettled timer effects.
    ///
    /// # Safety
    /// Every execution at these resident instruction addresses during the
    /// original occupancy must allow abandoning its whole Unit stack without
    /// leaving guards, live external borrows or owed cleanup. The original
    /// installed handler, native execution profile and processor-local
    /// controls must remain valid while the permission is live. The native
    /// unmask must order this publication before an IRQ can be delivered, for
    /// example by using an assembly unmask with a compiler memory clobber.
    /// A switch or terminal return closes this permission.
    pub unsafe fn allow_stop_in(&mut self, span: Range<usize>) -> Result<Occupancy, Error> {
        if self.fund.is_some() {
            return Err(Error::Unsupported);
        }
        if !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Protection);
        }
        // The integer-only stop contract cannot abandon a native segment.
        if self.segment {
            return Err(Error::Unsupported);
        }
        let running = self.running()?;
        running
            .local
            .allow_stop_in(span)
            .then_some(running.occupancy)
            .ok_or(Error::State)
    }

    /// Yield the processor. Success is returned after a new dispatch resumes this
    /// continuation.
    pub fn yield_now(&mut self) -> Result<(), Error> {
        if self.fund.is_some() {
            return Err(Error::Unsupported);
        }
        self.execution.leave(self.unit, None)
    }

    /// Wait for a deadline in this fixed processor's Sign clock domain.
    /// Success follows a trustworthy local sample reaching the original target.
    ///
    /// # Safety
    /// The resident dispatcher retains this exact Sign and its original
    /// comparator. It must be able to service every accepted wait, even
    /// while this Unit is off the processor, and keep a valid native wake path.
    /// For funded execution, the admitted stop bounds must also cover the
    /// complete masked Arm path, including every acquisition and release of
    /// its ordinary Turn and all failure paths to the covered span or actual
    /// departure. A single attempt or Fast mode alone does not prove this
    /// bound. The initial single-processor profile excludes all competing
    /// access to those owners during the masked path. A shared dispatcher
    /// scope currently rejects funded Wait before taking any Turn.
    pub unsafe fn wait_until<const N: usize>(
        &mut self,
        sign: &Sign<'_, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        if let Some(fund) = self.fund {
            fund.check_wait(self, sign, deadline)?;
        }
        self.execution.wait_until(self.unit, sign, deadline)
    }
}

struct Start {
    execution: &'static Execution,
    entry: Entry,
    fund: Option<&'static Fund<'static>>,
    segment: bool,
}

extern "C" fn start(argument: *const ()) -> ! {
    // On first entry this points to the suspended dispatcher's live Start.
    let start = unsafe { argument.cast::<Start>().read() };
    let Start {
        execution, entry, ..
    } = start;
    let (_, local) = execution.local().expect("attached processor");
    let unit = local.running().expect("authorized Kernel Unit").unit();
    let mut current = Current {
        execution,
        unit,
        local: PhantomData,
        fund: start.fund,
        segment: start.segment,
    };
    let value = entry(&mut current);
    if let Some(fund) = start.fund {
        fund.end(&current, value);
    }
    let Err(error) = execution.end(unit, value);
    execution.terminal.reject(format_args!(
        "FAIL Limen execution: terminal leave {error:?}\n"
    ))
}
