//! Preserve a yielded Kernel stack across exact admission withdrawal.
use guest::execution::Resident;
use limen_server::{
    basis::room::{AdmissionId, Occupancy},
    cross::execution::{self as handoff, Error},
};

pub fn readmit_yielded(execution: &Resident, original: Occupancy) -> AdmissionId {
    let units = &execution.units;
    let room = &execution.room;
    let unit = original.unit();
    handoff::withdraw_ready(units, room, unit, original.admission()).unwrap();
    assert_eq!(handoff::stop_dormant(units, room, unit), Err(Error::Busy));

    let interim = handoff::submit(units, room, unit).unwrap();
    assert_ne!(interim, original.admission());
    assert_eq!(
        handoff::withdraw_ready(units, room, unit, original.admission()),
        Err(Error::Gone)
    );
    // This admission never ran. The prior stack remains owed by the Unit.
    room.withdraw_unstarted(unit, interim).unwrap();
    assert_eq!(handoff::stop_dormant(units, room, unit), Err(Error::Busy));

    let replacement = handoff::submit(units, room, unit).unwrap();
    assert_ne!(replacement, interim);
    replacement
}
