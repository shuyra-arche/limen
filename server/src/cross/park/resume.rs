//! Joint admission and delivery of a resolved source observation.

use {
    crate::{
        basis::{
            room::{self, Class, Occupancy, Room},
            sign::{TockId, WaitResult},
            unit::WaitDestination,
        },
        utils::sync::treaty::TurnAccess,
    },
    metal::processor::treaty::{Continuation, ProcessorId},
};

use super::Error;
use crate::cross::continuation::{Current, UnitPool};

pub(super) fn check_arm(
    held: &mut TurnAccess<'_>,
    current: &Current,
    original: Occupancy,
    timed: bool,
) -> Result<&'static Continuation, Error> {
    let units = held.access(&current.units.state).expect("Unit");
    units.check_wait_result_slot(current.id())?;
    let (binding, continuation) = units.live(current.id())?;
    if current.fund_entry().is_some()
        || binding.class != Class::Ordinary
        || binding.affinity.paired()
        || (timed
            && !binding
                .affinity
                .fixed(ProcessorId::new(original.processor())))
    {
        return Err(Error::Unsupported);
    }
    held.access(&current.room.state)
        .expect("Room")
        .check_observation_arm(original)?;
    Ok(continuation)
}

/// Deliver the winning result after its sources have retired and Room has
/// accepted the original machine departure.
pub(super) fn deliver_result(
    held: &mut TurnAccess<'_>,
    units: &UnitPool,
    room: &Room,
    wait: TockId,
    original: Occupancy,
    outcome: WaitResult,
) -> Result<bool, Error> {
    let (units, room) = held
        .access_pair(&units.state, &room.state)
        .expect("Unit and Room");
    let destination = units.wait_destination(original.unit())?;
    match room.settle_observation(original, wait) {
        Ok(()) => {
            if let WaitDestination::Receive(recipient) = destination {
                recipient.publish(wait, outcome);
            }
            Ok(true)
        }
        Err(room::Error::Busy) => Ok(false),
        Err(error) => Err(error.into()),
    }
}
