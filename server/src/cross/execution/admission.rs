//! Trusted supply, participation and Unit publication.

use crate::cross::mapping::internal::{Binding, ContextSlot, Custody};
use crate::{
    basis::{
        cage::{CageOwner, CageRef, CageTarget},
        nest::{ContextId, ContextPermit},
        pend::{HOLDING_TURNS, HoldingAccess},
        room::{AdmissionId, Admissions, Occupancy, Participants, Processors, Room, RoomState},
        unit::{
            self, ExecutionMemory, KernelProfile, Origin, Queue, Stacks, UnitId, UnitRecord, Units,
        },
    },
    metal::{
        processor::treaty::{self, DispatchSet, Dispatchers, LocalExecution, Major, ProcessorId},
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace, turn_capacity},
    },
};

use super::{
    Current, Entry, Error, KernelBinding, UnitPool, current::start, dispatch::dispatcher,
    with_unit_room,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstablishError {
    WrongProcessor,
    Unsupported,
    SettlementSupply,
    Storage,
}

/// The original handoff and independent supplies, returned before ownership.
pub struct EstablishFailure<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize = 2,
> {
    pub major: Major,
    pub stacks: &'static mut Stacks<STACKS>,
    pub records: &'static mut [UnitRecord<KernelBinding>],
    pub admissions: &'static mut Admissions<ADMISSIONS>,
    pub participants: &'static mut Participants<PARTICIPANTS>,
    pub dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
    pub reason: EstablishError,
}

pub(super) const UNIT_PROJECTION_TURNS: usize =
    1 + crate::basis::nest::UNIT_VIEW_LIMIT * (4 + 2 * crate::basis::pend::MAX_DEPTH);

pub(super) const fn settlement_nodes(has_nest: bool, has_cage: bool) -> usize {
    2 + has_nest as usize + has_cage as usize
}

/// Establish independent resident supplies on the original native major.
///
/// The major's permanent ordinary Executor and node supply give this Room
/// a settlement path before any Unit publishes or any dispatcher attaches.
/// Terminal settlement can run on that executor without Room participation.
/// There is no processor removal in this profile. Every attached worker
/// must independently be able to perform the largest terminal commit.
pub fn establish<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
    major: Major,
    profile: KernelProfile,
    stacks: &'static mut Stacks,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
) -> Result<(UnitPool, Room, DispatchSet<Occupancy>), EstablishFailure<ADMISSIONS, PARTICIPANTS>> {
    establish_with_stacks(
        major,
        profile,
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    )
}

/// Establish a Unit pool using the platform's actual prepaid stack count.
pub fn establish_with_stacks<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize,
>(
    major: Major,
    profile: KernelProfile,
    stacks: &'static mut Stacks<STACKS>,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
) -> Result<
    (UnitPool, Room, DispatchSet<Occupancy>),
    EstablishFailure<ADMISSIONS, PARTICIPANTS, STACKS>,
> {
    // Both profiles allow an original Cage. Reserve the largest possible
    // joint terminal plan independently of the smaller publication plan.
    let settlement_nodes = settlement_nodes(profile == KernelProfile::Context, true);
    let reason = if !major.is_current() {
        Some(EstablishError::WrongProcessor)
    } else if !treaty::cooperative_ready() {
        Some(EstablishError::Unsupported)
    } else if !treaty::can_switch() || !turn_capacity().is_some_and(|n| n >= settlement_nodes) {
        Some(EstablishError::SettlementSupply)
    } else if STACKS == 0
        || !Units::accepts(records)
        || !admissions.accepts()
        || !participants.accepts()
    {
        Some(EstablishError::Storage)
    } else {
        None
    };
    if let Some(reason) = reason {
        return Err(EstablishFailure {
            major,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
            reason,
        });
    }
    let units = Units::new(stacks, records);
    let dispatchers = dispatchers.bind();
    let room = Room::new(
        units.scope(),
        dispatchers.identity(),
        settlement_nodes,
        admissions,
        participants,
    );
    Ok((unit::Pool::new(units, profile), room, dispatchers))
}

/// Attach the current Executor from its permanent dispatcher stack.
pub fn attach(room: &Room, dispatchers: &DispatchSet<Occupancy>) -> Result<(), Error> {
    let (id, _) = qualify_attachment(room, dispatchers)?;
    room.state.acquire(|room| room.attach(id))??;
    Ok(())
}

/// Construct a dormant Kernel Unit. Its entry's return value is its End.
///
/// # Safety
///
/// The caller supplies a trusted supervisor entry whose compiler and
/// callees fit the eligible prepaid Unit stack (16 KiB by default). They
/// preserve the established translation and trap configuration,
/// processor-local registers, and the selected backend's
/// interrupt and extension restrictions. Any local borrow must allow suspension at
/// `yield_now`. The Unit stays on the constructing processor.
pub unsafe fn create(units: &UnitPool, entry: Entry) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    create_unit(units, entry, Some(processor), None, None)
}

/// Appoint a Direct Unit whose cooperative suspension points can be terminal.
///
/// # Safety
/// In addition to the requirements of `create`, the entry must be safe to
/// abandon at each cooperative Yield or Wait, including one already left
/// and withdrawn. At those points every obligation, reference, guard and
/// native effect must be settled or held independently of its stack. A
/// running entry may instead return normally to discharge its stack. Keep
/// its resident dispatcher and any accepted wait service available.
pub unsafe fn create_stoppable(units: &UnitPool, entry: Entry) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let mut binding = ordinary_binding(entry, Some(processor));
    binding.stoppable = true;
    publish_unit(units, binding)
}

/// Publish a fixed-local direct Unit with a trusted appointment of its
/// supervisor. The original supervisor and child share the same Unit pool.
/// The relationship stays observable until the child finishes, even if the
/// supervisor returns first.
///
/// # Safety
/// The caller appoints the supervisor and entry for this trusted platform.
/// The processor, stack and native execution obligations are those of `create`.
pub unsafe fn create_supervised(
    units: &UnitPool,
    entry: Entry,
    supervisor: UnitId,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let binding = ordinary_binding(entry, Some(processor));
    let origin = Origin {
        creator: None,
        supervisor: Some(supervisor),
    };
    publish_with_plan(
        units,
        binding,
        None,
        None,
        None,
        origin,
        None,
        &mut TurnWorkspace::<1>::new(),
    )
    .map(|(unit, _)| unit)
}

impl Current {
    /// Publish a child with an explicitly appointed Cage and memory binding.
    /// A Fresh target returns its independent close authority. An Existing
    /// target retains its original owner. Supervision remains optional.
    ///
    /// # Safety
    /// Appoint the target namespace, any native Context and the entry under
    /// the trusted platform contract of `create_local`. A Context child is
    /// fixed to its creating processor and the exact admitted native binding.
    pub unsafe fn create_bound_child(
        &self,
        entry: Entry,
        supervisor: Option<UnitId>,
        cage: CageTarget,
        memory: Option<Binding>,
    ) -> Result<(UnitId, Option<CageOwner>), Error> {
        let occupancy = self.occupancy()?;
        let processor = ProcessorId::new(occupancy.processor());
        publish_bound(
            self.units,
            entry,
            processor,
            cage,
            memory,
            Origin {
                creator: Some(self.id()),
                supervisor,
            },
            Some((self.room, occupancy)),
        )
    }

    /// Create a fixed-local direct Unit from this actual execution. The
    /// creator's identity is recorded by value. Supervision is optional and
    /// the child receives neither its creator's Cage nor control of its peers.
    ///
    /// # Safety
    /// The caller appoints the entry and any supervisor under the same trusted
    /// contract as `create_supervised`. The entry must satisfy `create`.
    pub unsafe fn create_child(
        &self,
        entry: Entry,
        supervisor: Option<UnitId>,
    ) -> Result<UnitId, Error> {
        if self.units.profile != KernelProfile::Direct {
            return Err(Error::Unsupported);
        }
        let occupancy = self.occupancy()?;
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        let origin = Origin {
            creator: Some(self.id()),
            supervisor,
        };
        with_unit_room(self.units, self.room, |units, room| {
            room.check_occupied(occupancy)?;
            let id = units.vacant()?;
            let binding = ordinary_binding(entry, Some(processor));
            units
                .publish(id, binding, origin, start)
                .map_err(|(_, error)| error)?;
            Ok(id)
        })
    }
}

/// Construct a Unit eligible to resume on any attached compatible processor.
///
/// # Safety
///
/// The entry must satisfy `create` except for affinity. Every live value
/// at Yield must allow transfer to another processor. The entry must release
/// processor-local borrows and protection before Yield and reacquire local state
/// on the destination processor.
pub unsafe fn create_migratable(units: &UnitPool, entry: Entry) -> Result<UnitId, Error> {
    create_unit(units, entry, None, None, None)
}

/// Bind a new trusted Kernel Unit to this exact live Cage.
///
/// # Safety
/// The entry must satisfy the requirements of `create`. The supplied
/// space must have been appointed by the trusted constructor.
pub unsafe fn create_in_cage(
    units: &UnitPool,
    entry: Entry,
    space: CageRef,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    create_unit(units, entry, Some(processor), Some(space), None)
}

/// Publish a fixed-local trusted Unit with an explicit execution environment
/// and an independently selected namespace. A Fresh namespace and its sole
/// initial binding become visible in the same commit as the Unit.
///
/// # Safety
/// Appoint the target Cage, entry, supervisor and any native Context. The
/// entry and its addressing/processor obligations are those of `create_local`.
/// Retain or transfer the independent close authority returned for Fresh.
pub unsafe fn create_bound(
    units: &UnitPool,
    entry: Entry,
    supervisor: Option<UnitId>,
    cage: CageTarget,
    memory: Option<Binding>,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    publish_bound(
        units,
        entry,
        processor,
        cage,
        memory,
        Origin {
            creator: None,
            supervisor,
        },
        None,
    )
}

fn publish_bound(
    units: &UnitPool,
    entry: Entry,
    processor: ProcessorId,
    cage: CageTarget,
    memory: Option<Binding>,
    origin: Origin,
    creator: Option<(&Room, Occupancy)>,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    if let Some(memory) = memory {
        return publish_bound_context(units, entry, processor, cage, memory, origin, creator);
    }
    if units.profile != KernelProfile::Direct {
        return Err(Error::Unsupported);
    }
    let mut workspace = TurnWorkspace::<3>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("original Unit owner");
    cage.plan(&mut plan);
    if let Some((room, _)) = creator {
        plan.insert(&room.state).expect("original creator Room");
    }
    plan.acquire(TurnMode::Slow, |held| {
        if let Some((room, occupancy)) = creator {
            held.access(&room.state)
                .expect("original creator Room")
                .check_occupied(occupancy)?;
        }
        let unit = held.access(&units.state).expect("Unit owner").vacant()?;
        commit_binding(
            held,
            units,
            unit,
            ordinary_binding(entry, Some(processor)),
            Some(cage),
            origin,
        )
    })?
}

// Keep the Context projection working set off the Direct continuation's stack.
#[inline(never)]
fn publish_bound_context(
    units: &UnitPool,
    entry: Entry,
    processor: ProcessorId,
    cage: CageTarget,
    memory: Binding,
    origin: Origin,
    creator: Option<(&Room, Occupancy)>,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    publish_with_plan(
        units,
        ordinary_binding(entry, Some(processor)),
        Some(cage),
        Some(memory),
        None,
        origin,
        creator,
        &mut TurnWorkspace::<{ 5 + UNIT_PROJECTION_TURNS }>::new(),
    )
}

/// Publish a fixed-local Unit bound to this original installed Nest.
///
/// # Safety
/// The entry satisfies `create`, and the caller appoints the exact live Nest
/// and any Cage for this Unit. The trusted native continuation must preserve
/// the original installed Nest until the Unit leaves.
pub unsafe fn create_local(
    units: &UnitPool,
    entry: Entry,
    nest: &Custody<'_, '_>,
    cage: Option<CageRef>,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    create_unit(
        units,
        entry,
        Some(processor),
        cage,
        Some(nest.execution_binding()),
    )
}

/// Publish a fixed-local supervisor Unit under the exact independently
/// installed Context. The resident slot is the trusted processor owner's
/// authority. The joint publication rechecks both gates and hardware.
///
/// # Safety
/// The trusted entry and all stack, code, suspension and Cage obligations
/// are identical to create_local. Keep the complete working environment
/// available to this Unit through its original Ended commit.
pub unsafe fn create_in_cpu_context(
    units: &UnitPool,
    entry: Entry,
    slot: &ContextSlot,
    context: ContextId,
    cage: Option<CageRef>,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    create_unit(
        units,
        entry,
        Some(processor),
        cage,
        Some(slot.execution_binding(context)?),
    )
}

/// Use an exact, revocable Context grant for the initial Unit association.
/// The accepted execution reference belongs to the Unit through its Ended
/// commit. Revocation orders subsequent publications against the original
/// complete branch. No processor slot or trusted Nest editor is lent out.
///
/// # Safety
/// The supervisor entry, native stack, continuity, optional Cage and
/// fixed-local restrictions are the same as for create_in_cpu_context.
pub unsafe fn create_with_context_permit(
    units: &UnitPool,
    entry: Entry,
    native: Binding,
    permit: HoldingAccess<ContextPermit>,
    cage: Option<CageRef>,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let binding = ordinary_binding(entry, Some(processor));
    let mut workspace = TurnWorkspace::<{ 4 + HOLDING_TURNS + UNIT_PROJECTION_TURNS }>::new();
    publish_with_plan(
        units,
        binding,
        cage.map(CageTarget::Existing),
        Some(native),
        Some(permit),
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
}

fn create_unit(
    units: &UnitPool,
    entry: Entry,
    affinity: Option<ProcessorId>,
    space: Option<CageRef>,
    memory: Option<Binding>,
) -> Result<UnitId, Error> {
    publish_unit_with_space(units, ordinary_binding(entry, affinity), space, memory)
}

pub(super) fn ordinary_binding(entry: Entry, affinity: Option<ProcessorId>) -> KernelBinding {
    KernelBinding {
        #[cfg(target_arch = "riscv64")]
        fault: None,
        entry,
        stoppable: false,
        affinity,
        queue: Queue::Ordinary,
        memory: ExecutionMemory::Direct,
        cage: None,
        span: None,
        extension: None,
    }
}

pub(super) fn publish_unit(units: &UnitPool, binding: KernelBinding) -> Result<UnitId, Error> {
    publish_unit_with_space(units, binding, None, None)
}

pub(super) fn publish_unit_with_space(
    units: &UnitPool,
    binding: KernelBinding,
    space: Option<CageRef>,
    memory: Option<Binding>,
) -> Result<UnitId, Error> {
    let mut workspace = TurnWorkspace::<{ 4 + UNIT_PROJECTION_TURNS }>::new();
    publish_with_plan(
        units,
        binding,
        space.map(CageTarget::Existing),
        memory,
        None,
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
}

fn publish_with_plan<'a, const N: usize>(
    units: &'a UnitPool,
    mut binding: KernelBinding,
    space: Option<CageTarget>,
    memory: Option<Binding>,
    grant: Option<HoldingAccess<ContextPermit>>,
    origin: Origin,
    creator: Option<(&'a Room, Occupancy)>,
    workspace: &mut TurnWorkspace<'a, N>,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    if memory.is_some() != (units.profile == KernelProfile::Context) {
        return Err(Error::Unsupported);
    }
    let views = memory
        .map(|native| native.logical.unit_views(native.qualification()))
        .transpose()?;
    let mut plan = workspace.plan();
    if let Some(views) = &views {
        views.plan(&mut plan)?;
    }
    plan.insert(&units.state).expect("Unit owner");
    if let Some((room, _)) = creator {
        plan.insert(&room.state).expect("creating Room");
    }
    if let Some(nest) = memory {
        nest.plan(&mut plan)?;
    }
    if let Some(space) = space {
        space.plan(&mut plan);
    }
    if let Some(grant) = grant {
        grant
            .plan(&mut plan)
            .map_err(crate::basis::nest::Error::Pend)?;
    }
    plan.acquire(TurnMode::Slow, |held| {
        if let Some((room, occupancy)) = creator {
            held.access(&room.state)
                .expect("creating Room")
                .check_occupied(occupancy)?;
        }
        if let Some(grant) = grant {
            let authority = grant
                .resolve(held)
                .map_err(crate::basis::nest::Error::Pend)?;
            if !authority.admits_unit(memory.expect("Context admission").context()) {
                return Err(crate::basis::nest::Error::Scope.into());
            }
        }
        let unit = held.access(&units.state).expect("Unit owner").vacant()?;
        if let Some(nest) = memory {
            let native = nest.check_admission(held)?;
            let affinity = binding.affinity.ok_or(Error::Unsupported)?;
            if native.processor() != affinity.get() {
                return Err(crate::basis::nest::Error::Scope.into());
            }
            views
                .as_ref()
                .expect("original memory admission")
                .validate(nest.logical, held, unit)?;
            let reference = held
                .access(nest.logical.state())
                .expect("original Nest owner")
                .retain(nest.logical, unit)?;
            binding.memory = ExecutionMemory::Context {
                reference,
                native: nest,
            };
        }
        let position = binding
            .memory
            .reference()
            .and_then(|reference| reference.position());
        let result = commit_binding(held, units, unit, binding, space, origin);
        if result.is_err()
            && let Some(nest) = memory
        {
            held.access(nest.logical.state())
                .expect("original Nest owner")
                .release(nest.context(), unit, position)
                .expect("original unpublished Nest reference");
        }
        result
    })?
}

fn commit_binding(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    unit: UnitId,
    mut binding: KernelBinding,
    space: Option<CageTarget>,
    origin: Origin,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    let prepared = if let Some(target) = space {
        let (cage, prepared) = target.bind_now(held)?;
        binding.cage = Some(cage);
        Some(prepared)
    } else {
        None
    };
    let pool = held.access(&units.state).expect("Unit owner");
    let reservation = pool.check_origin(origin).and_then(|()| pool.reserve(start));
    let reservation = match reservation {
        Ok(reservation) => reservation,
        Err(error) => {
            if let Some(space) = binding.cage {
                space.release(held);
            }
            if let Some(prepared) = prepared {
                prepared.cancel(held);
            }
            return Err(error.into());
        }
    };
    assert_eq!(reservation.id, unit);
    pool.commit_reserved(reservation, binding, origin);
    Ok((unit, prepared.and_then(|target| target.publish(held))))
}

pub fn submit(units: &UnitPool, room: &Room, unit: UnitId) -> Result<AdmissionId, Error> {
    with_unit_room(units, room, |units, room| submit_held(units, room, unit))
}

pub(super) fn submit_held(
    units: &mut Units<KernelBinding>,
    room: &mut RoomState,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    let binding = units.live(unit)?.0;
    let processors = match (&binding.extension, binding.affinity) {
        (Some(lease), _) => {
            let (original, peer) = lease.supply().processors();
            Processors::Qualified(original, peer)
        }
        (None, Some(original)) => Processors::Qualified(original, None),
        (None, None) => Processors::Any,
    };
    Ok(room.submit(unit, processors, binding.queue)?)
}

/// Release an exact Ready admission of an ordinary cooperative Direct Unit.
/// A prior Yield has already left the CPU. Its stack and any settled return
/// stay with the live Unit until a new admission resumes it.
pub fn withdraw_ready(
    units: &UnitPool,
    room: &Room,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        let started = room.ready_started(unit, admission)?;
        let (binding, continuation) = units.live(unit)?;
        if binding.queue != Queue::Ordinary
            || !matches!(binding.memory, ExecutionMemory::Direct)
            || binding.extension.is_some()
        {
            return Err(Error::Unsupported);
        }
        #[cfg(target_arch = "riscv64")]
        if binding.fault.is_some() {
            return Err(Error::Unsupported);
        }
        // The exact Ready placement under both Turns excludes native writes
        // and a concurrent entry. Async recovery belongs to its original admission.
        if unsafe { continuation.suspended() } {
            return Err(Error::Unsupported);
        }
        if started {
            units.retain_stack(unit).expect("validated live Unit");
        }
        room.cancel_ready(unit).expect("validated exact Ready");
        Ok(())
    })
}

pub(super) fn qualify_attachment(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    let local = dispatcher(room, dispatchers)?;
    if turn_capacity().ok_or(Error::Protection)? < room.settlement_nodes {
        return Err(Error::Capacity);
    }
    Ok(local)
}
