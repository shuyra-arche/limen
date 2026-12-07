//! The original Executor's attachment to an existing Room.
mod error;
#[cfg(limen_target)]
pub mod establishment;
pub mod funded;

use crate::cross::continuation::check_dispatchers;
use crate::{
    basis::room::{Occupancy, Room},
    metal::{
        processor::treaty::{DispatchSet, LocalExecution, ProcessorId},
        sync::treaty::{TurnAcquireError, turn_capacity},
    },
};
pub use error::Error;

/// Attach the current Executor from its permanent dispatcher stack.
pub fn attach(room: &Room, dispatchers: &DispatchSet<Occupancy>) -> Result<(), Error> {
    let (id, _) = qualify_attachment(room, dispatchers)?;
    room.state.acquire(|room| room.attach(id))??;
    Ok(())
}

pub(in crate::cross) fn qualify_attachment(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    check_dispatchers(room, dispatchers).map_err(|_| Error::Protection)?;
    let local = dispatchers.current_dispatcher()?;
    if turn_capacity().ok_or(Error::Protection)? < room.settlement_nodes {
        return Err(TurnAcquireError::Capacity.into());
    }
    Ok(local)
}
