//! Admit the exact live Unit to its Room under both owners' Turns.
use super::execution::Error;
use crate::cross::continuation::{UnitPool, with_unit_room};
use crate::cross::holding::unit::with_permit;
use crate::{
    basis::{
        room::{AdmissionId, Class, Processors, Room, RoomState},
        unit::{KernelBinding, Pool, Records, UnitId, UnitPermit, UnitRights},
    },
    cross::HoldingSource,
    metal::sync::treaty::TurnMode,
};

pub fn submit<Entry, Native, Material, Supply>(
    units: &Pool<KernelBinding<Entry, Native>, Material, Supply>,
    room: &Room,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    with_unit_room(units, room, |units, room| submit_held(units, room, unit))
}

fn submit_held<Entry, Native, Material, Supply>(
    units: &mut Records<KernelBinding<Entry, Native>, Material, Supply>,
    room: &mut RoomState,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    let binding = units.live_binding(unit)?;
    let processors = match (&binding.extension, binding.affinity) {
        (Some(lease), _) => {
            let (original, peer) = lease.supply().processors();
            Processors::Qualified(original, peer)
        }
        (None, Some(original)) => Processors::Qualified(original, None),
        (None, None) => Processors::Any,
    };
    Ok(room.submit(unit, processors, binding.class)?)
}

pub fn submit_with_permit<'a, Entry, Native, Material, Supply>(
    units: &Pool<KernelBinding<Entry, Native>, Material, Supply>,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<AdmissionId, Error> {
    with_permit(
        units,
        Some(room),
        source,
        UnitRights::SUBMIT,
        mode,
        |unit, held| {
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("Unit and Room");
            submit_held(units, room, unit)
        },
    )
}

/// Release an exact Ready admission of an ordinary cooperative Unit.
/// The Unit retains its stack, original bindings and any settled return.
/// Dispatch under a later admission checks the original execution environment.
pub fn withdraw_ready(
    units: &UnitPool,
    room: &Room,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        let started = room.ready_started(unit, admission)?;
        let (binding, continuation) = units.live(unit)?;
        if binding.class != Class::Ordinary || binding.extension.is_some() {
            return Err(Error::Unsupported);
        }
        if binding.fault().is_some() {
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
