//! Trusted construction completed in one joint Turn, without retained request history.

use crate::cross::continuation::{
    Current, Entry, ExecutionEntry, KernelBinding, UnitPool, UserProgram, with_unit_room,
};
use core::ops::Range;

#[cfg(limen_target)]
use crate::basis::room::Class;

use super::{Error, UNIT_PROJECTION_PINS, UNIT_PROJECTION_TURNS, materials::Materials};
use {
    crate::{
        basis::{
            cage::{CageLocator, CageOwner, CageTarget},
            nest::{DeckId, DeckPermit, Placement, SpanId, SpanPhase},
            pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
            room::{Occupancy, Room},
            sign::{Sign, SignId},
            unit::{KernelProfile, Origin, UnitId, fault::FaultSlot},
        },
        cross::custody::internal::{Binding, Custody, DeckSlot},
        utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
    metal::{
        chrono::treaty::{Clock, Deadline},
        memory::mmu::treaty::Privilege,
        processor::treaty::{self, ProcessorId, extension::Supply},
    },
};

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

/// Create a fixed-local Direct Unit with a resident native preemption span.
/// Ordinary dispatch may suspend and resume the Unit there on a scheduling tick.
///
/// # Safety
/// The entry must satisfy `create`. Appoint the exact half-open range of
/// resident instructions safe for asynchronous suspension throughout the
/// Unit's lifetime. At every possible capture PC, preserve the native
/// profile and keep all linear obligations settled or independently owned
/// even if the Unit is never scheduled again. No guard, exclusive machine
/// control or borrow needed by the dispatcher or another Unit may be held.
/// Keep the code, stack and original processor available across recovery.
/// Order publication before enabling IRQ delivery. Outside the appointed
/// span, enable delivery only in code qualified for ordinary IRQ return.
/// Restore the backend's required interrupt mask before cooperative handoff.
pub unsafe fn create_preemptible(
    units: &UnitPool,
    entry: Entry,
    span: Range<usize>,
) -> Result<UnitId, Error> {
    if span.start == 0 || span.is_empty() {
        return Err(Error::State);
    }
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let mut binding = ordinary_binding(entry, Some(processor));
    binding.span = Some((span.start, span.end));
    publish_unit(units, binding)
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
    publish_direct(units, binding, None, origin, None).map(|(unit, _)| unit)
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
                .publish(id, binding, origin)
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
    space: CageLocator,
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
    publish_direct(
        units,
        ordinary_binding(entry, Some(processor)),
        Some(cage),
        origin,
        creator,
    )
}

fn publish_direct(
    units: &UnitPool,
    binding: KernelBinding,
    cage: Option<CageTarget>,
    origin: Origin,
    creator: Option<(&Room, Occupancy)>,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    if units.profile != KernelProfile::Direct {
        return Err(Error::Unsupported);
    }
    let mut workspace = TurnWorkspace::<3>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("original Unit owner");
    if let Some(cage) = cage {
        cage.plan(&mut plan);
    }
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
        commit_binding(held, units, unit, binding, cage, None, origin)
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
    publish_context(
        units,
        ordinary_binding(entry, Some(processor)),
        Some(cage),
        memory,
        ContextAdmission::Trusted,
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
    cage: Option<CageLocator>,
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

/// Appoint a fixed-local User(0x8004) Unit in an original owned context.
/// The Cage, Seat and immutable first instruction publish together.
/// The intrinsic control relations use the Unit's independent continuation.
///
/// # Safety
/// The trusted founder retains the exact read/execute code, writable
/// nonexecutable stack, readonly argument data without writable aliases,
/// and settled translations through the original Ended commit. The
/// supplied values are not read from an unqualified user pointer.
pub unsafe fn create_user_local(
    units: &UnitPool,
    program: UserProgram,
    native: Binding,
    permit: HoldingAccess<DeckPermit>,
    cage: CageLocator,
) -> Result<UnitId, Error> {
    publish_user_local(
        units,
        program,
        native,
        cage,
        None,
        ContextAdmission::Permit(permit),
    )
}

/// Publish a fixed-local User on the exact root of the original Fund.
///
/// # Safety
/// The immutable image, original mapping retention and stack requirements
/// of [create_user_local] apply. The caller certifies the native User entry,
/// integer trap capture, local timer drain, and intrinsic control tail
/// against the original Fund bounds.
#[cfg(limen_target)]
pub unsafe fn create_funded_user_local(
    units: &UnitPool,
    room: &'static Room,
    fund: crate::basis::room::FundId,
    image: treaty::user::Image,
    native: Binding,
    permit: HoldingAccess<DeckPermit>,
    cage: CageLocator,
) -> Result<UnitId, Error> {
    room.check_scope(units.scope)?;
    publish_user_local(
        units,
        UserProgram {
            image,
            route: None,
            initial: None,
        },
        native,
        cage,
        None,
        ContextAdmission::FundedUser(permit, room, fund),
    )
}

/// One prepaid recovery registration for an immutable User image. It is
/// attached only to the original installed Deck and the supplied local clock.
pub struct UserFaultSource<'clock, const N: usize> {
    pub slot: &'static FaultSlot,
    pub span: SpanId,
    pub sign: &'static Sign<'static, N, Occupancy>,
    pub deadline: Deadline<'clock>,
}

/// Appoint an initially dormant User Unit with one prepaid recovery attempt
/// in its original source. The attempt's history is retained through End.
///
/// # Safety
/// The requirements of create_user_local apply. Retain the original fault
/// delivery service, its reserved supplies and the appointed Sign through
/// the corresponding User recovery or terminal settlement.
pub unsafe fn create_user_local_recoverable<const N: usize>(
    units: &UnitPool,
    program: UserProgram,
    native: Binding,
    permit: HoldingAccess<DeckPermit>,
    cage: CageLocator,
    source: UserFaultSource<'_, N>,
) -> Result<UnitId, Error> {
    if !treaty::user::supported() {
        return Err(Error::Unsupported);
    }
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let clock = source.sign.clock;
    let deadline = clock.count_for(source.deadline).ok_or(Error::State)?;
    if clock.processor() != processor.get()
        || deadline == u64::MAX
        || clock.sample().ok_or(Error::State)?.count() >= deadline
    {
        return Err(Error::State);
    }
    let recovery = UserRecovery {
        slot: source.slot,
        span: source.span,
        sign: source.sign.identity(),
        clock,
        deadline,
    };
    publish_user_local(
        units,
        program,
        native,
        cage,
        None,
        ContextAdmission::RecoverableUser(permit, &recovery),
    )
}

/// Publish U with its original, one-use first-admission position. Rejection
/// returns the same untouched supply before the binding becomes visible.
///
/// # Safety
/// The prerequisites and lifetime of create_user_local apply.
#[cfg(limen_target)]
pub unsafe fn create_first_user_local(
    units: &UnitPool,
    program: UserProgram,
    native: Binding,
    permit: HoldingAccess<DeckPermit>,
    cage: CageLocator,
    first: &'static mut crate::basis::unit::FirstAdmission,
) -> Result<
    (UnitId, &'static crate::basis::unit::FirstAdmission),
    (Error, &'static mut crate::basis::unit::FirstAdmission),
> {
    let original = core::ptr::from_mut(first);
    let position = unsafe { &*original };
    match publish_user_local(
        units,
        program,
        native,
        cage,
        Some(position),
        ContextAdmission::Permit(permit),
    ) {
        Ok(id) => Ok((id, position)),
        // An unpublished binding cannot have escaped with the reference.
        Err(error) => Err((error, unsafe { &mut *original })),
    }
}

fn publish_user_local(
    units: &UnitPool,
    program: UserProgram,
    native: Binding,
    cage: CageLocator,
    first: Option<&'static crate::basis::unit::FirstAdmission>,
    admission: ContextAdmission<'_>,
) -> Result<UnitId, Error> {
    if !treaty::user::supported() {
        return Err(Error::Unsupported);
    }
    // Only a funded entry can omit the routed-call receiver.
    #[cfg(limen_target)]
    let intrinsic = matches!(admission, ContextAdmission::FundedUser(..));
    #[cfg(not(limen_target))]
    let intrinsic = false;
    if !program.image.valid() || program.route.is_none() != intrinsic {
        return Err(Error::State);
    }
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let mut binding = KernelBinding::new(ExecutionEntry::User8004(program), Some(processor));
    #[cfg(limen_target)]
    if let Some(first) = first {
        binding.defer_first(first);
    }
    #[cfg(not(limen_target))]
    let _ = first;
    match admission {
        #[cfg(limen_target)]
        ContextAdmission::FundedUser(_, _, fund) => binding.class = Class::Funded(fund),
        _ => binding.stoppable = true,
    }
    let mut workspace = TurnWorkspace::<{ 6 + HOLDING_TURNS + UNIT_PROJECTION_TURNS }>::new();
    publish_context(
        units,
        binding,
        Some(CageTarget::Existing(cage)),
        native,
        admission,
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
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
    slot: &DeckSlot,
    context: DeckId,
    cage: Option<CageLocator>,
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
    permit: HoldingAccess<DeckPermit>,
    cage: Option<CageLocator>,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let binding = ordinary_binding(entry, Some(processor));
    let mut workspace = TurnWorkspace::<{ 4 + HOLDING_TURNS + UNIT_PROJECTION_TURNS }>::new();
    publish_context(
        units,
        binding,
        cage.map(CageTarget::Existing),
        native,
        ContextAdmission::Permit(permit),
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
}

pub(super) fn publish_funded_context(
    units: &UnitPool,
    binding: KernelBinding,
    native: Binding,
    permit: HoldingAccess<DeckPermit>,
) -> Result<UnitId, Error> {
    let mut workspace = TurnWorkspace::<{ 4 + HOLDING_TURNS + UNIT_PROJECTION_TURNS }>::new();
    publish_context(
        units,
        binding,
        None,
        native,
        ContextAdmission::Permit(permit),
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
}

#[cfg(limen_target)]
pub(super) struct FundedPeer<'a> {
    pub(super) room: &'static Room,
    pub(super) fund: crate::basis::room::FundId,
    pub(super) home: Binding,
    pub(super) previous: metal::memory::mmu::treaty::Context,
    pub(super) peer: &'a metal::memory::mmu::internal::Peer,
    pub(super) native: metal::memory::mmu::treaty::Context,
}

#[cfg(limen_target)]
pub(super) fn publish_funded_peer(
    units: &UnitPool,
    binding: KernelBinding,
    space: Option<CageLocator>,
    target: Binding,
    permit: HoldingAccess<DeckPermit>,
    fund: FundedPeer<'_>,
) -> Result<UnitId, Error> {
    let mut workspace = TurnWorkspace::<{ 9 + HOLDING_TURNS + UNIT_PROJECTION_TURNS }>::new();
    publish_context(
        units,
        binding,
        space.map(CageTarget::Existing),
        target,
        ContextAdmission::FundedPeer(permit, &fund),
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
}

/// Publish a cooperative Kernel Unit for the current processor and one
/// explicitly designated, original peer of the same installed Deck.
///
/// This trusted profile cannot be produced by a delegated BindUnit permit.
/// The first supported profile is RV64 ordinary integer Yield and End.
///
/// # Safety
/// Satisfy the requirements of `create_migratable` and keep the same
/// authorized code, stack storage, mappings and cooperative save layout live
/// on both designated processors. No processor-local borrow, protection or
/// outstanding native operation may cross a Yield. A later execution uses
/// that processor's own newly admitted peer, not the first peer as authority.
#[cfg(limen_target)]
pub unsafe fn create_migratable_in_context(
    units: &UnitPool,
    entry: Entry,
    memory: Binding,
    peer: &'static metal::memory::mmu::internal::Peer,
) -> Result<UnitId, Error> {
    if !treaty::paired_context_supported() {
        return Err(Error::Unsupported);
    }
    let original = treaty::try_current_processor().ok_or(Error::Protection)?;
    let target = ProcessorId::new(peer.processor());
    if target == original {
        return Err(crate::basis::nest::Error::Scope.into());
    }
    let mut binding = ordinary_binding(entry, Some(original));
    binding.affinity = crate::basis::unit::Affinity::Paired {
        original,
        peer: target,
    };
    publish_context(
        units,
        binding,
        None,
        memory,
        ContextAdmission::Paired(peer),
        Origin::default(),
        None,
        &mut TurnWorkspace::<{ 4 + UNIT_PROJECTION_TURNS }>::new(),
    )
    .map(|(unit, _)| unit)
}

fn create_unit(
    units: &UnitPool,
    entry: Entry,
    affinity: Option<ProcessorId>,
    space: Option<CageLocator>,
    memory: Option<Binding>,
) -> Result<UnitId, Error> {
    publish_unit_with_space(units, ordinary_binding(entry, affinity), space, memory)
}

pub(super) fn ordinary_binding(entry: Entry, affinity: Option<ProcessorId>) -> KernelBinding {
    KernelBinding::new(ExecutionEntry::Kernel(entry), affinity)
}

pub(super) fn publish_unit(units: &UnitPool, binding: KernelBinding) -> Result<UnitId, Error> {
    publish_unit_with_space(units, binding, None, None)
}

pub(super) fn publish_unit_with_space(
    units: &UnitPool,
    binding: KernelBinding,
    space: Option<CageLocator>,
    memory: Option<Binding>,
) -> Result<UnitId, Error> {
    match memory {
        Some(memory) => publish_unit_in_context(units, binding, space, memory),
        None => publish_direct(
            units,
            binding,
            space.map(CageTarget::Existing),
            Origin::default(),
            None,
        )
        .map(|(unit, _)| unit),
    }
}

#[inline(never)]
fn publish_unit_in_context(
    units: &UnitPool,
    binding: KernelBinding,
    space: Option<CageLocator>,
    memory: Binding,
) -> Result<UnitId, Error> {
    let mut workspace = TurnWorkspace::<{ 4 + UNIT_PROJECTION_TURNS }>::new();
    publish_context(
        units,
        binding,
        space.map(CageTarget::Existing),
        memory,
        ContextAdmission::Trusted,
        Origin::default(),
        None,
        &mut workspace,
    )
    .map(|(unit, _)| unit)
}

struct UserRecovery {
    slot: &'static FaultSlot,
    span: SpanId,
    sign: SignId,
    clock: &'static Clock,
    deadline: u64,
}

enum ContextAdmission<'recovery> {
    Trusted,
    Permit(HoldingAccess<DeckPermit>),
    RecoverableUser(HoldingAccess<DeckPermit>, &'recovery UserRecovery),
    #[cfg(limen_target)]
    FundedUser(
        HoldingAccess<DeckPermit>,
        &'static Room,
        crate::basis::room::FundId,
    ),
    #[cfg(limen_target)]
    FundedPeer(HoldingAccess<DeckPermit>, &'recovery FundedPeer<'recovery>),
    #[cfg(limen_target)]
    Paired(&'static metal::memory::mmu::internal::Peer),
}

fn publish_context<'a, const N: usize>(
    units: &'a UnitPool,
    binding: KernelBinding,
    space: Option<CageTarget>,
    memory: Binding,
    admission: ContextAdmission<'_>,
    origin: Origin,
    creator: Option<(&'a Room, Occupancy)>,
    workspace: &mut TurnWorkspace<'a, N>,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    if units.profile != KernelProfile::Context {
        return Err(Error::Unsupported);
    }
    let views = memory.logical.unit_views(memory.qualification())?;
    let mut pins = [const { None }; UNIT_PROJECTION_PINS + HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    views.plan(&mut plan)?;
    plan.insert(&units.state).expect("Unit owner");
    if let Some((room, _)) = creator {
        plan.insert(&room.state).expect("creating Room");
    }
    memory.plan(&mut plan)?;
    if let Some(space) = space {
        space.plan(&mut plan);
    }
    if let ContextAdmission::Permit(grant) | ContextAdmission::RecoverableUser(grant, _) = admission
    {
        grant
            .plan(&mut plan)
            .map_err(crate::basis::nest::Error::Pend)?;
    }
    #[cfg(limen_target)]
    if let ContextAdmission::FundedPeer(permit, fund) = admission {
        plan.insert(&fund.room.state).expect("original Fund");
        fund.home.plan(&mut plan)?;
        permit
            .plan(&mut plan)
            .map_err(crate::basis::nest::Error::Pend)?;
    }
    #[cfg(limen_target)]
    if let ContextAdmission::FundedUser(permit, room, _) = admission {
        plan.insert(&room.state).expect("original Fund");
        permit
            .plan(&mut plan)
            .map_err(crate::basis::nest::Error::Pend)?;
    }
    if let ContextAdmission::RecoverableUser(_, recovery) = admission {
        recovery.slot.plan(&mut plan).expect("original user fault");
    }
    plan.acquire(TurnMode::Slow, |held| {
        if let Some((room, occupancy)) = creator {
            held.access(&room.state)
                .expect("creating Room")
                .check_occupied(occupancy)?;
        }
        qualify_context_grant(held, memory, &admission)?;
        let unit = held.access(&units.state).expect("Unit owner").vacant()?;
        let native = memory.check_admission(held)?;
        #[cfg(limen_target)]
        if matches!(binding.entry, ExecutionEntry::User8004(_))
            && !treaty::user::context_supported(native)
        {
            return Err(Error::Unsupported);
        }
        #[cfg(limen_target)]
        if let ContextAdmission::Paired(peer) = admission {
            memory.check_peer(held, peer)?;
        }
        let affinity = binding.affinity.original().ok_or(Error::Unsupported)?;
        #[cfg(limen_target)]
        if let ContextAdmission::FundedUser(_, room, fund) = admission {
            if !treaty::user::funded_supported(native) {
                return Err(Error::Unsupported);
            }
            let room = held.access(&room.state).expect("original Fund");
            if room.fund(affinity, fund)?.link != Some(memory.original.id) {
                return Err(Error::Protection);
            }
            room.check_funded_admission(fund)?;
        }
        #[cfg(limen_target)]
        if let ContextAdmission::FundedPeer(_, fund) = admission {
            memory.check_peer(held, fund.peer)?;
            fund.home.check_open(held)?;
            if native != fund.native || fund.home.native_held(held, false)? != fund.previous {
                return Err(Error::Protection);
            }
            let room = held.access(&fund.room.state).expect("original Fund");
            if room.fund(affinity, fund.fund)?.link != Some(fund.home.original.id) {
                return Err(Error::Protection);
            }
            room.check_funded_admission(fund.fund)?;
        }
        if native.processor() != affinity.get() {
            return Err(crate::basis::nest::Error::Scope.into());
        }
        views.refresh_for_unit(memory.logical, held, unit)?;
        let created = commit_binding(held, units, unit, binding, space, Some(memory), origin)?;
        bind_user_recovery(held, units, unit, &admission);
        Ok(created)
    })?
}

// Recovery-specific projections do not enlarge the ordinary construction
// frame. The caller still holds the same original joint Turn throughout.
#[inline(never)]
fn qualify_context_grant(
    held: &mut TurnAccess<'_>,
    memory: Binding,
    admission: &ContextAdmission<'_>,
) -> Result<(), Error> {
    let (grant, recovery) = match *admission {
        ContextAdmission::Permit(grant) => (grant, None),
        #[cfg(limen_target)]
        ContextAdmission::FundedPeer(grant, _) => (grant, None),
        #[cfg(limen_target)]
        ContextAdmission::FundedUser(grant, _, _) => (grant, None),
        ContextAdmission::RecoverableUser(grant, recovery) => (grant, Some(recovery)),
        _ => return Ok(()),
    };
    let authority = grant
        .resolve(held)
        .map_err(crate::basis::nest::Error::Pend)?;
    if !authority.admits_unit(memory.context()) {
        return Err(crate::basis::nest::Error::Scope.into());
    }
    if let Some(recovery) = recovery {
        if !authority.admits_recovery(memory.context()) {
            return Err(crate::basis::nest::Error::Scope.into());
        }
        recovery.slot.check_vacant(held)?;
        if recovery.clock.sample().ok_or(Error::State)?.count() >= recovery.deadline {
            return Err(Error::State);
        }
        let state = held.access(memory.logical.state()).expect("original Nest");
        let source = state
            .placement_source(Placement::Reserved(recovery.span))?
            .ok_or(crate::basis::nest::Error::Scope)?;
        if state.span_observation(recovery.span)?.phase != SpanPhase::Open
            || source.privilege(memory.context())? != Privilege::User
        {
            return Err(crate::basis::nest::Error::Scope.into());
        }
    }
    Ok(())
}

#[inline(never)]
fn bind_user_recovery(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    unit: UnitId,
    admission: &ContextAdmission<'_>,
) {
    if let ContextAdmission::RecoverableUser(permit, recovery) = *admission {
        units
            .bind_fault(
                held,
                unit,
                recovery.slot,
                recovery.span,
                permit,
                recovery.deadline,
                recovery.sign,
            )
            .expect("preflighted original User fault supply");
    }
}

fn commit_binding(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    unit: UnitId,
    mut binding: KernelBinding,
    space: Option<CageTarget>,
    memory: Option<Binding>,
    origin: Origin,
) -> Result<(UnitId, Option<CageOwner>), Error> {
    // Check the Cage gate before claiming a continuation stack. A closed
    // target still rejects construction when that independent supply is full.
    let cage = space.map(|target| target.prepare_now(held)).transpose()?;
    let pool = held.access(&units.state).expect("Unit owner");
    let reservation = match pool
        .check_origin(origin)
        .and_then(|()| pool.reserve_in(memory.map(Binding::context)))
    {
        Ok(reservation) => reservation,
        Err(error) => {
            if let Some(cage) = cage {
                cage.cancel(held);
            }
            return Err(error.into());
        }
    };
    assert_eq!(reservation.id, unit);
    let materials = Materials::prepare(held, units, reservation, Ok(cage), memory)?;
    binding.cage = match materials.bind_cage(held) {
        Ok(cage) => cage,
        Err(error) => {
            materials.cancel(held, units, memory.map(|native| native.logical));
            return Err(error);
        }
    };
    Ok(materials.publish(held, units, binding, memory, origin))
}

/// Construct an ordinary Unit with one exclusive native
/// component supply. The supply is returned on failure or settled End.
///
/// # Safety
/// The entry satisfies `create`. The original native segment, material
/// and described hardware stay valid. A local profile requires the actual
/// installed Nest and a fixed-local supply. Recoverable or discardable
/// entry requires its exact native span and additional safety contract.
pub unsafe fn create_segment(
    units: &UnitPool,
    entry: Entry,
    supply: &'static Supply,
    nest: Option<&Custody<'_, '_>>,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    if !treaty::cooperative_ready() || !treaty::can_switch() {
        return Err(Error::Unsupported);
    }
    let lease = supply.claim(processor).map_err(|error| match error {
        treaty::extension::ClaimError::Busy => Error::Busy,
        treaty::extension::ClaimError::Processor => Error::Unsupported,
    })?;
    let mut binding = KernelBinding::new(ExecutionEntry::Kernel(entry), supply.affinity());
    binding.extension = Some(lease);
    publish_unit_with_space(units, binding, None, nest.map(Custody::execution_binding))
}
