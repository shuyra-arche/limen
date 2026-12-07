//! The original Executor's attachment to an existing Room.
#[cfg(limen_target)]
pub mod establishment;
pub mod funded;

use crate::cross::{execution::Error, occupancy::entry::dispatcher};
use crate::{
    basis::room::{Occupancy, Room},
    metal::{
        processor::treaty::{DispatchSet, LocalExecution, ProcessorId},
        sync::treaty::{TurnAcquireError, turn_capacity},
    },
};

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
    let local = dispatcher(room, dispatchers)?;
    if turn_capacity().ok_or(Error::Protection)? < room.settlement_nodes {
        return Err(TurnAcquireError::Capacity.into());
    }
    Ok(local)
}
