//! The Unit's original continuation and terminal settlement.
pub(in crate::cross) mod current;
pub mod ending;
#[cfg(limen_target)]
mod segment;
pub use current::Current;

use crate::{
    basis::{
        room::{self, Occupancy, Room},
        unit,
    },
    cross::execution::Error,
    metal::{
        processor::treaty::{self, DispatchSet, Dispatcher, LocalExecution, ProcessorId},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

pub(in crate::cross) type Entry = fn(&mut Current) -> u64;

pub(in crate::cross) const fn settlement_nodes(has_nest: bool, has_cage: bool) -> usize {
    2 + has_nest as usize + has_cage as usize
}
pub(in crate::cross) fn with_unit_room<B, M, S, R>(
    units: &unit::Pool<B, M, S>,
    room: &room::Room,
    operation: impl FnOnce(&mut unit::Records<B, M, S>, &mut room::RoomState) -> Result<R, Error>,
) -> Result<R, Error> {
    room.check_scope(units.scope)?;
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    // Returning from a Unit must be able to commit its terminal leave
    // under contention. Queue in canonical order before changing either owner.
    plan.acquire(TurnMode::Slow, |held| {
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("complete Unit and Room plan");
        operation(units, room)
    })?
}

/// The Unit's native cooperative entry and placement.
pub type KernelBinding = unit::KernelBinding<Entry, crate::cross::mapping::internal::Binding>;

/// The Unit owner for trusted cooperative entries.
pub type UnitPool = unit::KernelPool<KernelBinding>;

pub(in crate::cross) fn check_dispatchers(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(), Error> {
    if room.dispatchers != dispatchers.identity() {
        return Err(Error::Protection);
    }
    Ok(())
}

pub(in crate::cross) fn local(
    records: &'static [Dispatcher<Occupancy>],
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    treaty::try_current_processor().ok_or(Error::Protection)?;
    treaty::current(records).ok_or(Error::Unsupported)
}
