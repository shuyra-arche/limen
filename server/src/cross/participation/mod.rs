//! The original Executor's attachment to an existing Room.
mod error;
#[cfg(limen_target)]
pub mod establishment;
pub mod funded;

use crate::cross::continuation::check_dispatchers;
pub use error::Error;
use {
    crate::{
        basis::room::{Occupancy, Room},
        utils::sync::treaty::{TurnAcquireError, turn_capacity},
    },
    metal::processor::treaty::{DispatchSet, LocalExecution, ProcessorId},
};
#[cfg(limen_target)]
use {
    crate::{
        cross::custody::internal::Binding,
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::{
        memory::mmu::treaty::Context,
        processor::treaty::{self, RuntimeEntry},
    },
};

/// Attach the current Executor from its permanent dispatcher stack.
pub fn attach(room: &Room, dispatchers: &DispatchSet<Occupancy>) -> Result<(), Error> {
    let (id, _) = qualify_attachment(room, dispatchers)?;
    room.state.acquire(|room| room.attach(id))??;
    Ok(())
}

/// Attach a fixed-local dispatcher to its original Room from the exact
/// bound address environment. Direct/Bare attachment is unchanged.
#[cfg(limen_target)]
pub fn attach_in(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    binding: Binding,
) -> Result<(), Error> {
    check_dispatchers(room, dispatchers).map_err(|_| Error::Protection)?;
    let (processor, _) = dispatchers.resident_dispatcher()?;
    if turn_capacity().ok_or(Error::Protection)? < room.settlement_nodes {
        return Err(TurnAcquireError::Capacity.into());
    }
    let mut work = TurnWorkspace::<4>::new();
    let mut plan = work.plan();
    plan.insert(&room.state).map_err(|_| Error::Capacity)?;
    binding.plan(&mut plan).map_err(|_| Error::Protection)?;
    plan.acquire(TurnMode::Fast, |held| {
        let context = binding
            .check_admission(held)
            .map_err(|_| Error::Protection)?;
        if context.processor() != processor.get() || !treaty::cooperative_ready_in(Some(context)) {
            return Err(Error::Unsupported);
        }
        held.access(&room.state)
            .expect("original Room")
            .attach(processor)?;
        Ok(())
    })?
}

/// Transfer to the resident dispatcher from one already-installed Nest use.
///
/// # Safety
/// Same ownership, continuity and off-stack settlement rules as
/// DispatchSet::run. The original Nest use and dispatcher mappings remain
/// retained after the transition. No Turn guard crosses the native switch.
#[cfg(limen_target)]
pub unsafe fn run_in<T>(
    dispatchers: &DispatchSet<Occupancy>,
    binding: Binding,
    entry: &'static RuntimeEntry<T>,
) -> Result<!, Error> {
    let context = current(binding)?;
    match unsafe { dispatchers.run_in_context(context, entry) } {
        Ok(never) => never,
        Err(error) => Err(error.into()),
    }
}

#[cfg(limen_target)]
pub(super) fn current(binding: Binding) -> Result<Context, Error> {
    let mut work = TurnWorkspace::<3>::new();
    let mut plan = work.plan();
    binding.plan(&mut plan).map_err(|_| Error::Protection)?;
    plan.acquire(TurnMode::Fast, |held| {
        binding.check_admission(held).map_err(|_| Error::Protection)
    })?
}

pub(in crate::cross) fn qualify_attachment(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    check_dispatchers(room, dispatchers).map_err(|_| Error::Protection)?;
    #[cfg(not(limen_target))]
    let local = dispatchers.current_dispatcher()?;
    #[cfg(limen_target)]
    let local = if dispatchers.on_mapped_minor() {
        dispatchers.resident_dispatcher()?
    } else {
        dispatchers.current_dispatcher()?
    };
    if turn_capacity().ok_or(Error::Protection)? < room.settlement_nodes {
        return Err(TurnAcquireError::Capacity.into());
    }
    Ok(local)
}
