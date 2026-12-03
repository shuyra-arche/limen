//! Submit and withdraw exact Unit admissions under the Unit and Room owners.

use super::{Error, KernelBinding, UnitPool, with_unit_room};
use crate::basis::{
    room::{AdmissionId, Processors, Room, RoomState},
    unit::{ExecutionMemory, Queue, UnitId, Units},
};

pub fn submit(units: &UnitPool, room: &Room, unit: UnitId) -> Result<AdmissionId, Error> {
    with_unit_room(units, room, |units, room| submit_held(units, room, unit))
}

pub(super) fn submit_held(
    units: &mut Units<KernelBinding>,
    room: &mut RoomState,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    let binding = units.live(unit)?.0;
    let processors = match (&binding.extension, binding.affinity) {
        (Some(lease), _) => {
            let (original, peer) = lease.supply().processors();
            Processors::Qualified(original, peer)
        }
        (None, Some(original)) => Processors::Qualified(original, None),
        (None, None) => Processors::Any,
    };
    Ok(room.submit(unit, processors, binding.queue)?)
}

/// Release an exact Ready admission of an ordinary cooperative Direct Unit.
/// A prior Yield has already left the CPU. Its stack and any settled return
/// stay with the live Unit until a new admission resumes it.
pub fn withdraw_ready(
    units: &UnitPool,
    room: &Room,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        let started = room.ready_started(unit, admission)?;
        let (binding, continuation) = units.live(unit)?;
        if binding.queue != Queue::Ordinary
            || !matches!(binding.memory, ExecutionMemory::Direct)
            || binding.extension.is_some()
        {
            return Err(Error::Unsupported);
        }
        #[cfg(target_arch = "riscv64")]
        if binding.fault.is_some() {
            return Err(Error::Unsupported);
        }
        // The exact Ready placement under both Turns excludes native writes
        // and a concurrent entry. Async recovery belongs to its original admission.
        if unsafe { continuation.suspended() } {
            return Err(Error::Unsupported);
        }
        if started {
            units.retain_stack(unit).expect("validated live Unit");
        }
        room.cancel_ready(unit).expect("validated exact Ready");
        Ok(())
    })
}
