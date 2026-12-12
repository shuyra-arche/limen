//! A resident dispatcher retains one unentered ordinary managed occupancy.

use super::{Error, entry::Start};
use {
    crate::{
        basis::{
            room::{Occupancy, Room},
            unit::{KernelProfile, UnitId},
        },
        cross::{
            continuation::{UnitPool, check_dispatchers, with_unit_room},
            custody::internal::Binding,
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
    metal::{
        memory::mmu::treaty::Context,
        processor::treaty::{
            DispatchSet, LocalExecution, ProcessorId, Terminal, cooperative_ready_in,
        },
    },
};

pub(super) fn dispatcher(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    room.check_scope(units.scope)?;
    check_dispatchers(room, dispatchers)?;
    if units.profile != KernelProfile::Context {
        return Err(Error::Unsupported);
    }
    Ok(dispatchers.resident_dispatcher()?)
}

/// Hold one ordinary cooperative Unit on its already installed owned root.
/// Its original Room admission and Unit retain the target and stack; the
/// resident dispatcher alone records the unique right to arm or withdraw.
/// No machine translation or Unit instruction is issued by this operation.
pub fn prepare(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<Option<Occupancy>, Error> {
    let (processor, local) = dispatcher(units, room, dispatchers)?;
    if !local.can_prepare() {
        return Err(Error::Busy);
    }
    let Some((candidate, target)) = with_unit_room(units, room, |units, room| {
        let Some(candidate) = room.nominate(processor)? else {
            return Ok::<_, Error>(None);
        };
        let binding = units.live_binding(candidate.unit())?;
        if binding.affinity.paired() {
            return Err(Error::Unsupported);
        }
        Ok(Some((
            candidate,
            binding.memory.native().ok_or(Error::State)?,
        )))
    })?
    else {
        return Ok(None);
    };
    let native = cooperative(target)?;
    joint(units, room, target, |held| {
        check_current(held, target, native)?;
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("original Unit and Room");
        room.check_candidate_ready(candidate)?;
        original(units, candidate.unit(), target)?;
        let occupancy = room.prepare_occupancy(candidate)?;
        local.prepare(occupancy);
        Ok(Some(occupancy))
    })
}

/// Consume the exact preparation only after the current native translation,
/// original Unit binding and Room gates all agree. A rejection leaves that
/// preparation intact for retry or withdrawal on the original dispatcher.
pub fn enter(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
    terminal: Terminal,
) -> Result<Occupancy, Error> {
    let (_, local) = dispatcher(units, room, dispatchers)?;
    if local.prepared() != Some(occupancy) {
        return Err(Error::Gone);
    }
    let unit = occupancy.unit();
    let target = units.state.acquire(|units| source(units, unit))??;
    let native = cooperative(target)?;
    let (context, start) = joint(units, room, target, |held| {
        check_current(held, target, native)?;
        let (unit_records, room_state) = held
            .access_pair(&units.state, &room.state)
            .expect("original Unit and Room");
        let (binding, context) = original(unit_records, unit, target)?;
        let start = Start {
            units,
            room,
            dispatchers: dispatchers.records(),
            terminal,
            entry: binding.entry,
            funded: None,
            segment: false,
            stoppable: binding.stoppable,
        };
        room_state.arm_prepared(occupancy)?;
        local.arm_prepared(occupancy, native);
        Ok((context, start))
    })?;
    // The original occupancy and published local window survive the Turn.
    // First entry copies Start from the still-resident dispatcher stack.
    unsafe { local.enter_armed(occupancy, context, (&raw const start).cast()) };
    Ok(occupancy)
}

/// Withdraw a known unentered preparation. This slice has no outstanding
/// native installation to recover. Restore an open admission with a fresh
/// identity, or release it if Stop closed it. There is no Leave receipt.
pub fn withdraw(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
) -> Result<(), Error> {
    let (_, local) = dispatcher(units, room, dispatchers)?;
    if local.prepared() != Some(occupancy) {
        return Err(Error::Gone);
    }
    room.state.acquire(|room| {
        room.withdraw_prepared(occupancy)?;
        local.withdraw_prepared(occupancy);
        Ok(())
    })?
}

type Records = crate::basis::unit::Units<crate::cross::continuation::KernelBinding>;

pub(super) fn source(units: &mut Records, unit: UnitId) -> Result<Binding, Error> {
    units
        .live_binding(unit)?
        .memory
        .native()
        .ok_or(Error::State)
}

pub(super) fn original(
    units: &mut Records,
    unit: UnitId,
    target: Binding,
) -> Result<
    (
        &crate::cross::continuation::KernelBinding,
        &'static metal::processor::treaty::Continuation,
    ),
    Error,
> {
    let (binding, continuation) = units.live(unit)?;
    let actual = binding.memory.native().ok_or(Error::State)?;
    if actual.original.id != target.original.id || actual.context() != target.context() {
        return Err(Error::State);
    }
    if binding.span.is_some() || binding.extension.is_some() || unsafe { continuation.suspended() }
    {
        return Err(Error::Unsupported);
    }
    Ok((binding, continuation))
}

pub(super) fn joint<R>(
    units: &UnitPool,
    room: &Room,
    target: Binding,
    change: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    let mut workspace = TurnWorkspace::<5>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    target.plan(&mut plan)?;
    plan.acquire(TurnMode::Slow, change)?
}

fn cooperative(target: Binding) -> Result<Context, Error> {
    let native = target.native()?;
    // Turn itself masks interrupts. Qualify the caller's actual cooperative
    // profile outside it; the instructions after release see that profile.
    if native.root().is_none() || !cooperative_ready_in(Some(native)) {
        return Err(Error::Unsupported);
    }
    Ok(native)
}

pub(super) fn check_current(
    held: &mut TurnAccess<'_>,
    target: Binding,
    expected: Context,
) -> Result<(), Error> {
    if target.check_execution(held)? != expected {
        return Err(Error::Busy);
    }
    Ok(())
}
