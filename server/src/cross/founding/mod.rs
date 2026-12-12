//! Trusted staged construction of cooperative Units. The request retains its
//! unpublished materials and historical receipt separately from Unit lifetime.

mod error;
mod funded;
pub(super) mod immediate;
mod materials;
mod request;

use crate::cross::continuation::{Current, UnitPool};
use core::{mem, num::NonZeroU64, ptr};

pub use error::Error;
pub use funded::{create_funded, create_funded_in_context, create_funded_segment};
#[cfg(limen_target)]
pub use funded::{create_funded_peer, create_funded_user_peer, create_preemptible_funded_peer};
use immediate::ordinary_binding;
pub use immediate::{
    UserFaultSource, create, create_bound, create_in_cage, create_in_cpu_context, create_local,
    create_migratable, create_preemptible, create_segment, create_stoppable, create_supervised,
    create_user_local, create_user_local_recoverable, create_with_context_permit,
};
#[cfg(limen_target)]
pub use immediate::{
    create_first_user_local, create_funded_user_local, create_migratable_in_context,
};
use materials::Materials;
use request::Stage;
pub use request::{CreateKey, CreateReceipt, CreateSlot, CreateStatus, PreparedUnit};
use {
    crate::{
        basis::{
            cage::{self, CageBind, CageTarget},
            nest::{
                self, DeckPermit,
                view::{ACTIVE_VIEW_PINS, ACTIVE_VIEW_TURNS, DeckViews, UNIT_VIEW_LIMIT},
            },
            pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
            room::{Occupancy, Room},
            unit::{
                KernelProfile, Origin, UnitId, UnitPermit, UnitReservation, UnitRights,
                founding::{ISSUE_TURNS, UnitIssues},
            },
        },
        cross::custody::internal::Binding,
        utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::processor::treaty::ProcessorId,
};

pub(super) const UNIT_PROJECTION_TURNS: usize = 1 + UNIT_VIEW_LIMIT * ACTIVE_VIEW_TURNS;
pub(super) const UNIT_PROJECTION_PINS: usize = UNIT_VIEW_LIMIT * ACTIVE_VIEW_PINS;

/// Identity of an appointed kernel entry. Replays refer to the same descriptor
/// even if the compiler merges machine code for two different functions.
pub struct KernelStart {
    entry: fn(&mut Current) -> u64,
    stoppable: bool,
}

impl KernelStart {
    pub const fn new(entry: fn(&mut Current) -> u64) -> Self {
        Self {
            entry,
            stoppable: false,
        }
    }

    /// Appoint an entry whose stack may be abandoned at cooperative Yield
    /// or Wait, including a suspension subsequently withdrawn from its Room.
    ///
    /// # Safety
    /// Every effect, obligation, guard and borrow still needed at a terminal
    /// suspension must already be settled or live independently of the stack.
    pub const unsafe fn stoppable(entry: fn(&mut Current) -> u64) -> Self {
        Self {
            entry,
            stoppable: true,
        }
    }
}

/// Exact independently revocable branches for an admission made by a Unit.
#[derive(Clone, Copy)]
pub struct CreatePermits {
    pub supervisor: Option<HoldingAccess<UnitPermit>>,
    pub cage: Option<HoldingAccess<CageBind>>,
    pub context: Option<HoldingAccess<DeckPermit>>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct BindingPermits {
    cage: Option<HoldingAccess<CageBind>>,
    context: Option<HoldingAccess<DeckPermit>>,
}

#[derive(Clone, Copy)]
struct Request {
    input: CreateInput,
    delegated: Option<BindingPermits>,
}

impl core::ops::Deref for Request {
    type Target = CreateInput;

    fn deref(&self) -> &CreateInput {
        &self.input
    }
}

#[derive(Clone, Copy)]
pub struct CreateInput {
    pub units: &'static UnitPool,
    pub entry: &'static KernelStart,
    pub processor: ProcessorId,
    pub origin: Origin,
    pub cage: Option<CageTarget>,
    pub memory: Option<Binding>,
    pub issues: Option<UnitIssues>,
    /// Optional externally held permission to add a member to this exact supervisor.
    pub supervisor_permit: Option<HoldingAccess<UnitPermit>>,
}

impl Request {
    fn matches(&self, other: &Self) -> bool {
        let memory = |binding: Binding| (binding.context(), binding.original.id);
        self.delegated == other.delegated
            && ptr::eq(self.units, other.units)
            && ptr::eq(self.entry, other.entry)
            && self.processor == other.processor
            && self.origin == other.origin
            && self.cage == other.cage
            && self.memory.map(memory) == other.memory.map(memory)
            && self.issues == other.issues
            && self.supervisor_permit == other.supervisor_permit
    }

    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        views: Option<&DeckViews<UNIT_VIEW_LIMIT>>,
        id: UnitId,
    ) -> Result<(), Error> {
        held.access(&self.units.state)
            .expect("Unit owner")
            .check_origin(self.origin)?;
        if let Some(memory) = &self.memory {
            self.validate_memory(held, views, id, memory)?;
        }
        self.validate_permits(held)?;
        if let Some(issues) = &self.issues {
            issues.check(held).map_err(Error::Issue)?;
            issues.check_capacity(held, self.units, id)?;
        }
        Ok(())
    }
    // Keep the native projection working set outside ordinary Unit admission.
    #[inline(never)]
    fn validate_memory(
        &self,
        held: &mut TurnAccess<'_>,
        views: Option<&DeckViews<UNIT_VIEW_LIMIT>>,
        id: UnitId,
        memory: &Binding,
    ) -> Result<(), Error> {
        let native = memory.check_admission(held)?;
        if native.processor() != self.processor.get() {
            return Err(crate::basis::nest::Error::Scope.into());
        }
        views
            .expect("original Context views")
            .refresh_for_unit(memory.logical, held, id)?;
        Ok(())
    }

    #[inline(never)]
    fn validate_permits(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if let Some(grant) = &self.supervisor_permit {
            self.validate_supervisor(held, grant)?;
        }
        if let Some(delegated) = &self.delegated {
            if let Some(grant) = &delegated.cage {
                self.validate_cage(held, grant)?;
            }
            if let Some(grant) = &delegated.context {
                self.validate_context(held, grant)?;
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn validate_supervisor(
        &self,
        held: &mut TurnAccess<'_>,
        grant: &HoldingAccess<UnitPermit>,
    ) -> Result<(), Error> {
        let permit = grant
            .resolve(held)
            .map_err(|error| Error::Issue(crate::basis::unit::founding::IssueError::Pend(error)))?;
        if self.origin.supervisor != Some(permit.unit())
            || !permit.rights().contains(UnitRights::ADMIT_MEMBER)
        {
            return Err(Error::Protection);
        }
        Ok(())
    }

    #[inline(never)]
    fn validate_cage(
        &self,
        held: &mut TurnAccess<'_>,
        grant: &HoldingAccess<CageBind>,
    ) -> Result<(), Error> {
        let permit = grant.resolve(held).map_err(cage::Error::Pend)?;
        if self.cage != Some(CageTarget::Existing(permit.reference())) {
            return Err(Error::Protection);
        }
        Ok(())
    }

    #[inline(never)]
    fn validate_context(
        &self,
        held: &mut TurnAccess<'_>,
        grant: &HoldingAccess<DeckPermit>,
    ) -> Result<(), Error> {
        let permit = grant.resolve(held).map_err(nest::Error::Pend)?;
        if !permit.admits_unit(self.memory.expect("delegated Context").context()) {
            return Err(Error::Protection);
        }
        Ok(())
    }
}

pub enum Creation {
    Prepared(PreparedUnit),
    InProgress,
    Published(CreateReceipt),
}

/// Begin or observe the exact named creation. Duplicate accepted inputs look
/// only at the original history, even after the child or its sources retire.
///
/// # Safety
/// The trusted caller appoints the actual creator, supervisor, entry, memory,
/// processor and first grants. The entry and its working environment must
/// satisfy the stack, native access and suspension contracts of `create` or
/// `create_local` through the resulting Unit's termination.
pub unsafe fn prepare_unit(key: CreateKey, request: CreateInput) -> Result<Creation, Error> {
    prepare(
        key,
        &Request {
            input: request,
            delegated: None,
        },
        None,
    )
}

impl Current {
    /// Capture the creator from this real execution. The Room and exact
    /// occupancy are rechecked jointly on a fresh preparation. Publication
    /// later rechecks the original creator's live Unit, even following migration.
    ///
    /// # Safety
    /// The selected entry, bindings, appointment and startup roles must meet
    /// the same trusted constructor obligations as `prepare_unit`.
    pub unsafe fn prepare_child(
        &self,
        key: CreateKey,
        request: CreateInput,
    ) -> Result<Creation, Error> {
        self.prepare_current(
            key,
            &mut Request {
                input: request,
                delegated: None,
            },
        )
    }

    /// Prepare a child using independently held admission permissions. Existing
    /// Cage and Context selections require their exact BIND and ADMIT_UNIT
    /// branches. Revocation closes publication of a pending preparation.
    ///
    /// # Safety
    /// The kernel entry, stack, processor, Fresh supplies and promised startup
    /// roles require the same trusted appointment as `prepare_child`.
    pub unsafe fn prepare_delegated_child(
        &self,
        key: CreateKey,
        mut request: CreateInput,
        permits: CreatePermits,
    ) -> Result<Creation, Error> {
        if request.origin.supervisor.is_some() != permits.supervisor.is_some()
            || (request.supervisor_permit.is_some()
                && request.supervisor_permit != permits.supervisor)
            || matches!(request.cage, Some(CageTarget::Existing(_))) != permits.cage.is_some()
            || request.memory.is_some() != permits.context.is_some()
        {
            return Err(Error::Protection);
        }
        request.supervisor_permit = permits.supervisor;
        self.prepare_current(
            key,
            &mut Request {
                input: request,
                delegated: Some(BindingPermits {
                    cage: permits.cage,
                    context: permits.context,
                }),
            },
        )
    }

    fn prepare_current(&self, key: CreateKey, request: &mut Request) -> Result<Creation, Error> {
        if !ptr::eq(request.units, self.units) {
            return Err(Error::Protection);
        }
        let occupancy = self.occupancy()?;
        request.input.origin.creator = Some(self.id());
        prepare(key, request, Some((self.room, occupancy)))
    }
}

fn prepare(
    key: CreateKey,
    request: &Request,
    caller: Option<(&'static Room, Occupancy)>,
) -> Result<Creation, Error> {
    if let Some(outcome) = key
        .slot
        .0
        .acquire(|record| key.existing(record, request))??
    {
        return Ok(outcome);
    }
    if request.memory.is_some() != (request.units.profile == KernelProfile::Context) {
        return Err(Error::Unsupported);
    }
    let mut joint = false;
    let result = with_creation(key, request, caller.map(|(room, _)| room), |held, views| {
        joint = true;
        if let Some(outcome) = key.existing(held.access(&key.slot.0).expect("request"), request)? {
            return Ok(outcome);
        }
        if let Some((room, occupancy)) = caller {
            held.access(&room.state)
                .expect("current Room")
                .check_occupied(occupancy)?;
        }
        let unit = held
            .access(&request.units.state)
            .expect("Unit owner")
            .vacant()?;
        request.validate(held, views, unit)?;
        let reservation = reserve_unit(key, request, held, unit)?;
        prepare_materials(key, request, held, reservation)?;
        Ok(Creation::Prepared(PreparedUnit {
            key,
            worker: NonZeroU64::MIN,
        }))
    });
    if joint {
        return result;
    }
    // A concurrent publisher can finish after the initial history lookup and
    // before discovery observes a closed source. Recheck the original key.
    match result {
        Err(error) => key
            .slot
            .0
            .acquire(|record| key.existing(record, request))??
            .ok_or(error),
        success => success,
    }
}

// The reservation and history admission complete under the same joint Turn.
// Do not keep the subsequent Cage and Context working set live on this stack
// while claiming a child stack or copying the accepted request into its slot.
#[inline(never)]
fn reserve_unit(
    key: CreateKey,
    request: &Request,
    held: &mut TurnAccess<'_>,
    unit: UnitId,
) -> Result<UnitReservation, Error> {
    let reservation = held
        .access(&request.units.state)
        .expect("Unit owner")
        .reserve_in(request.memory.map(Binding::context))?;
    assert_eq!(reservation.id, unit);
    held.access(&key.slot.0).expect("request").accept(request);
    Ok(reservation)
}

#[inline(never)]
fn prepare_materials(
    key: CreateKey,
    request: &Request,
    held: &mut TurnAccess<'_>,
    reservation: UnitReservation,
) -> Result<(), Error> {
    let cage = request.cage.map(|target| target.prepare(held)).transpose();
    let materials = Materials::prepare(held, request.units, reservation, cage, request.memory)?;
    held.access(&key.slot.0)
        .expect("request")
        .accepted
        .as_mut()
        .expect("accepted request")
        .stage = Stage::Prepared {
        worker: NonZeroU64::MIN,
        materials,
    };
    Ok(())
}

/// All parties validate under the original request and owner Turns. Every
/// pre-commit rejection returns the processing credential for retry or cancel.
pub fn publish_unit(prepared: PreparedUnit) -> Result<CreateReceipt, (Error, PreparedUnit)> {
    let key = prepared.key;
    let publish = || {
        let mut stored = None;
        key.slot.0.acquire(|record| {
            stored = Some(*prepared.request(record)?);
            Ok::<_, Error>(())
        })??;
        let request = stored.as_ref().expect("original preparation");
        with_creation(key, request, None, |held, views| {
            let record = held.access(&key.slot.0).expect("request");
            prepared.request(record)?;
            let Stage::Prepared { materials, .. } =
                &record.accepted.as_ref().expect("accepted request").stage
            else {
                unreachable!()
            };
            let id = materials.unit.id;
            request.validate(held, views, id)?;
            let commit = |held: &mut TurnAccess<'_>| {
                let accepted = held
                    .access(&key.slot.0)
                    .expect("request")
                    .accepted
                    .as_mut()
                    .expect("accepted request");
                let Stage::Prepared {
                    materials, worker, ..
                } = mem::replace(&mut accepted.stage, Stage::Cancelled)
                else {
                    unreachable!("validated private preparation");
                };
                let mut binding = ordinary_binding(request.entry.entry, Some(request.processor));
                binding.stoppable = request.entry.stoppable;
                binding.cage = match materials.bind_cage(held) {
                    Ok(cage) => cage,
                    Err(error) => {
                        held.access(&key.slot.0)
                            .expect("request")
                            .accepted
                            .as_mut()
                            .expect("accepted request")
                            .stage = Stage::Prepared { worker, materials };
                        return Err(error);
                    }
                };
                Ok::<_, Error>(materials.publish(
                    held,
                    request.units,
                    binding,
                    request.memory,
                    request.origin,
                ))
            };
            let (unit, fresh_owner, object) = if let Some(issues) = &request.issues {
                let (unit, fresh_owner, publication) =
                    issues.publish_with(held, request.units, commit)?;
                (unit, fresh_owner, Some(publication))
            } else {
                let (unit, fresh_owner) = commit(held)?;
                (unit, fresh_owner, None)
            };
            Ok(held
                .access(&key.slot.0)
                .expect("request")
                .publish(unit, fresh_owner, object))
        })
    };
    publish().map_err(|error| (error, prepared))
}

/// Close an unpublished request and return its actual prepared material.
pub fn cancel_unit(prepared: PreparedUnit) -> Result<(), (Error, PreparedUnit)> {
    cancel(prepared.key, Some(&prepared)).map_err(|error| (error, prepared))
}

impl CreateKey {
    /// The recovery owner can seal the current preparation directly, even if
    /// its former worker disappeared or the last processing number was used.
    pub fn cancel_pending(self) -> Result<(), Error> {
        cancel(self, None)
    }
}

fn cancel(key: CreateKey, owner: Option<&PreparedUnit>) -> Result<(), Error> {
    let request = key.slot.0.acquire(|record| {
        key.check(record)?;
        let accepted = record.accepted.as_ref().ok_or(Error::State)?;
        match &accepted.stage {
            Stage::Prepared { .. } => {
                let request = &accepted.request;
                Ok(Some((
                    request.units,
                    request.cage,
                    request.memory.map(|memory| memory.logical),
                )))
            }
            Stage::Cancelled if owner.is_none() => Ok(None),
            _ => Err(Error::State),
        }
    })??;
    let Some((units, cage, memory)) = request else {
        return Ok(());
    };
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    plan.insert(&key.slot.0).expect("request");
    plan.insert(&units.state).expect("Unit owner");
    if let Some(cage) = cage {
        cage.plan(&mut plan);
    }
    if let Some(memory) = memory {
        plan.insert(memory.state()).expect("original Nest owner");
    }
    plan.acquire(TurnMode::Slow, |held| {
        let record = held.access(&key.slot.0).expect("request");
        key.check(record)?;
        if let Some(prepared) = owner {
            prepared.request(record)?;
        }
        let accepted = record.accepted.as_mut().ok_or(Error::State)?;
        match &accepted.stage {
            Stage::Cancelled if owner.is_none() => return Ok(()),
            Stage::Prepared { .. } => {}
            _ => return Err(Error::State),
        }
        let Stage::Prepared { materials, .. } = mem::replace(&mut accepted.stage, Stage::Cancelled)
        else {
            unreachable!("original prepared request");
        };
        materials.cancel(held, units, memory);
        Ok(())
    })?
}

type Views = DeckViews<UNIT_VIEW_LIMIT>;

fn with_creation<R>(
    key: CreateKey,
    request: &Request,
    room: Option<&Room>,
    operation: impl FnOnce(&mut TurnAccess<'_>, Option<&Views>) -> Result<R, Error>,
) -> Result<R, Error> {
    if let Some(memory) = request.memory {
        with_context(key, request, room, memory, operation)
    } else if request.supervisor_permit.is_some()
        || request
            .delegated
            .as_ref()
            .is_some_and(|permits| permits.cage.is_some() || permits.context.is_some())
    {
        if request.issues.is_some() {
            with_workspace::<{ 4 + ISSUE_TURNS + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
                key, request, room, None, operation,
            )
        } else {
            // Delegated admission of an existing Cage or supervisor does
            // not also need the founding publication workspace.
            with_workspace::<{ 4 + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
                key, request, room, None, operation,
            )
        }
    } else if request.issues.is_some() {
        // The actual founding supply creates new records. No existing
        // authority needs to pin a dynamic lock for this joint publication.
        with_workspace::<{ 4 + ISSUE_TURNS }, 0, _>(key, request, room, None, operation)
    } else {
        with_workspace::<4, 0, _>(key, request, room, None, operation)
    }
}

#[inline(never)]
fn with_context<R>(
    key: CreateKey,
    request: &Request,
    room: Option<&Room>,
    memory: Binding,
    operation: impl FnOnce(&mut TurnAccess<'_>, Option<&Views>) -> Result<R, Error>,
) -> Result<R, Error> {
    let views = memory.logical.unit_views(memory.qualification())?;
    with_workspace::<
        { 6 + UNIT_PROJECTION_TURNS + ISSUE_TURNS + 3 * HOLDING_TURNS },
        { 3 * HOLDING_PINS + UNIT_PROJECTION_PINS },
        _,
    >(key, request, room, Some(&views), operation)
}

// Keep the larger Context and projection plan out of direct Kernel entries.
#[inline(never)]
fn with_workspace<const N: usize, const PINS: usize, R>(
    key: CreateKey,
    request: &Request,
    room: Option<&Room>,
    views: Option<&Views>,
    operation: impl FnOnce(&mut TurnAccess<'_>, Option<&Views>) -> Result<R, Error>,
) -> Result<R, Error> {
    let mut workspace = TurnWorkspace::<N>::new();
    let mut pins = [const { None }; PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    plan.insert(&key.slot.0).expect("request");
    plan.insert(&request.units.state).expect("Unit owner");
    if let Some(cage) = request.cage {
        cage.plan(&mut plan);
    }
    if let Some(memory) = request.memory {
        memory.plan(&mut plan)?;
        views.expect("Context views").plan(&mut plan)?;
    }
    if let Some(room) = room {
        plan.insert(&room.state).expect("current Room");
    }
    plan_permits(request, &mut plan)?;
    plan.acquire(TurnMode::Slow, |held| operation(held, views))?
}

#[inline(never)]
fn plan_permits(request: &Request, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
    if let Some(grant) = &request.supervisor_permit {
        grant
            .plan(plan)
            .map_err(|error| Error::Issue(crate::basis::unit::founding::IssueError::Pend(error)))?;
    }
    if let Some(delegated) = &request.delegated {
        if let Some(grant) = &delegated.cage {
            grant.plan(plan).map_err(cage::Error::Pend)?;
        }
        if let Some(grant) = &delegated.context {
            grant.plan(plan).map_err(nest::Error::Pend)?;
        }
    }
    if let Some(issues) = &request.issues {
        issues.plan(plan);
    }
    Ok(())
}
