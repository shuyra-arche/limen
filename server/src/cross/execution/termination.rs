//! Finish the exact Unit after Room has released the admission.

use crate::{
    basis::{
        cage::CageBinding,
        nest::ExecutionRef,
        room::Room,
        unit::{self, End, UnitId},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

use super::{Error, UnitPool, admission::settlement_nodes, with_unit_room};

/// Select cancellation for a Unit that has never been admitted to Room.
/// A successful submission wins against this operation. After a
/// cancellation, use `finish_end` and `reap` to release the slot.
pub fn stop_dormant(units: &UnitPool, room: &Room, unit: UnitId) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        if room.admitted(unit) {
            return Err(Error::Busy);
        }
        units.begin_end(unit, End::Cancelled).map_err(Error::from)
    })
}

pub fn finish_end(units: &UnitPool, room: &Room, unit: UnitId) -> Result<(), Error> {
    room.check_scope(units.scope)?;
    let (memory, space) = units.state.acquire(|units| {
        Ok::<_, unit::Error>(units.binding(unit)?.map_or((None, None), |binding| {
            (
                binding.memory.as_ref().map(ExecutionRef::binding),
                binding.cage.as_ref().map(CageBinding::reference),
            )
        }))
    })??;
    let mut workspace = TurnWorkspace::<{ settlement_nodes(true, true) }>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    if let Some(nest) = memory {
        plan.insert(nest.state()).expect("original Nest owner");
    }
    if let Some(space) = space {
        space.plan(&mut plan);
    }
    plan.acquire(TurnMode::Slow, |held| {
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("original owners");
        units.lifecycle(unit)?;
        if room.admitted(unit) {
            return Err(Error::Busy);
        }
        // The same joint commit publishes Ended, returns the native
        // continuation, and releases its one recoverable ExecutionRef.
        let binding = unsafe { units.finish_end(unit) }?;
        if let Some(binding) = binding {
            if let Some(reference) = binding.memory {
                let nest = memory.expect("bound Unit retains its original Nest");
                assert_eq!(reference.context(), nest.context());
                held.access(nest.state())
                    .expect("original Nest protection")
                    .release(reference.context().nest(), unit, reference.position())
                    .expect("original retained reference");
            }
            if let Some(binding) = binding.cage {
                assert!(Some(binding.reference()) == space);
                binding.release(held);
            }
        }
        Ok(())
    })?
}
