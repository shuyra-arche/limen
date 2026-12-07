//! Close the major's ordinary participation while its Unit is still running.

use core::{
    hint::spin_loop,
    sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    },
};
use guest::execution::Resident;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use limen_server::{
    basis::room::{Error, Occupancy},
    cross::continuation::Current,
    metal::sync::treaty::TurnLock,
};

static RUNNING: TurnLock<Option<Occupancy>> = TurnLock::new(None);
static CLOSED: AtomicBool = AtomicBool::new(false);

pub(super) fn await_remote_close(current: &Current) {
    let occupied = current.occupancy().unwrap();
    RUNNING
        .acquire(|original| assert!(original.replace(occupied).is_none()))
        .unwrap();
    // The original Unit stays on its own stack until the other processor
    // has closed its participation and observed this exact live occupancy.
    while !CLOSED.load(Acquire) {
        spin_loop();
    }
    assert_eq!(current.occupancy(), Ok(occupied));
}

pub(super) fn close_remote(execution: &Resident) {
    let occupied = loop {
        if let Some(occupied) = RUNNING.acquire(Option::take).unwrap() {
            break occupied;
        }
        spin_loop();
    };
    let round = occupied.participation();
    let room = &execution.room;
    let dispatchers = &execution.dispatchers;
    assert_ne!(room.local_participation(dispatchers).unwrap(), round);
    assert_eq!(room.begin_detach(round), Ok(Some(occupied)));
    assert_eq!(room.detach(dispatchers, round), Err(Error::Gone));
    assert_eq!(room.begin_detach(round), Ok(Some(occupied)));
    CLOSED.store(true, Release);
}

pub(super) fn vacate_and_reattach(execution: &Resident, original: Occupancy) {
    let room = &execution.room;
    let dispatchers = &execution.dispatchers;
    let round = original.participation();
    assert_eq!(room.local_participation(dispatchers), Ok(round));
    assert_eq!(room.detach(dispatchers, round), Err(Error::Busy));
    assert_eq!(dispatchers.pending_leave(), Ok(Some(original)));
    occupancy_leave::vacate(&execution.units, room, dispatchers, original).unwrap();
    assert_eq!(room.begin_detach(round), Ok(None));
    room.detach(dispatchers, round).unwrap();
    participation::attach(room, dispatchers).unwrap();
    assert_ne!(room.local_participation(dispatchers).unwrap(), round);
    assert_eq!(room.begin_detach(round), Err(Error::Gone));
}
