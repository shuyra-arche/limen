//! Preserve a yielded Kernel stack across exact admission withdrawal.
use guest::execution::Resident;
use limen_server::basis::room::{AdmissionId, Occupancy};
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;

pub fn readmit_yielded(execution: &Resident, original: Occupancy) -> AdmissionId {
    let units = &execution.units;
    let room = &execution.room;
    let unit = original.unit();
    admission::withdraw_ready(units, room, unit, original.admission()).unwrap();
    assert_eq!(
        ending::stop_dormant(units, room, unit),
        Err(EndingError::Busy)
    );

    let interim = admission::submit(units, room, unit).unwrap();
    assert_ne!(interim, original.admission());
    // A duplicate request cannot consume or replace the active admission.
    assert_eq!(
        admission::submit(units, room, unit),
        Err(AdmissionError::Busy)
    );
    assert_eq!(
        admission::withdraw_ready(units, room, unit, original.admission()),
        Err(AdmissionError::Gone)
    );
    // This admission never ran. The prior stack remains owed by the Unit.
    room.withdraw_unstarted(unit, interim).unwrap();
    assert_eq!(
        ending::stop_dormant(units, room, unit),
        Err(EndingError::Busy)
    );

    let replacement = admission::submit(units, room, unit).unwrap();
    assert_ne!(replacement, interim);
    replacement
}
