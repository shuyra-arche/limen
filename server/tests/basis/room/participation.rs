//! Detach an occupied round, preserving the saved Unit for a fresh attachment.
use guest::execution::Resident;
use limen_server::basis::room::{Error, Occupancy};
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;

pub fn detach_after_leave(execution: &'static Resident, original: Occupancy) {
    let room = &execution.room;
    let dispatchers = &execution.dispatchers;
    let round = original.participation();
    assert_eq!(room.local_participation(dispatchers), Ok(round));
    assert_eq!(room.detach(dispatchers, round), Err(Error::State));
    assert_eq!(room.begin_detach(round), Ok(Some(original)));
    assert_eq!(room.detach(dispatchers, round), Err(Error::Busy));
    assert_eq!(dispatchers.pending_leave(), Ok(Some(original)));

    occupancy_leave::vacate(&execution.units, room, dispatchers, original).unwrap();
    assert_eq!(room.begin_detach(round), Ok(None));
    assert_eq!(
        occupancy_entry::enter(&execution.units, room, dispatchers, execution.terminal),
        Err(OccupancyError::Busy),
    );
    room.detach(dispatchers, round).unwrap();
    assert_eq!(room.local_participation(dispatchers), Err(Error::Gone));
    assert_eq!(room.begin_detach(round), Err(Error::Gone));

    participation::attach(room, dispatchers).unwrap();
    let replacement = room.local_participation(dispatchers).unwrap();
    assert_ne!(replacement, round);
    assert_eq!(
        occupancy_leave::vacate(&execution.units, room, dispatchers, original),
        Err(OccupancyError::Gone)
    );
    assert_eq!(room.local_participation(dispatchers), Ok(replacement));
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    assert_eq!(room.begin_detach(round), Err(Error::Gone));
    assert_eq!(room.detach(dispatchers, round), Err(Error::Gone));
}
