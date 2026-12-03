//! Finish the exact Unit after Room has released the admission.

use crate::{
    basis::{
        cage::CageBinding,
        nest::ExecutionRef,
        room::Room,
        unit::{self, End, ExecutionMemory, UnitId},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

use super::{Error, UnitPool, admission::settlement_nodes, with_unit_room};

/// Select cancellation for a dormant Unit with an abandonable continuation.
/// An active admission or a withdrawn wait with an undelivered continuation
/// result retains the Unit. Finish and reap a cancelled Unit separately.
pub fn stop_dormant(units: &UnitPool, room: &Room, unit: UnitId) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        if room.admitted(unit) {
            return Err(Error::Busy);
        }
        if units.lifecycle(unit)? == unit::Lifecycle::Live {
            units
                .check_tick_result_slot(unit)
                .map_err(|_| Error::Busy)?;
        }
        units.begin_end(unit, End::Cancelled).map_err(Error::from)
    })
}

/// End an original Fixed Unit whose native execution has left the CPU.
/// Its member and Cell obligations stay live until the normal Ended commit.
///
/// # Safety
/// The trusted entry can abandon its parked continuation. Its stack holds
/// no outstanding cleanup, borrowed resource, or independent native effect.
pub unsafe fn stop_ready_fixed(
    units: &UnitPool,
    room: &Room,
    fixed: &crate::cross::mapping::fixed::Custody<'_, '_>,
    unit: UnitId,
) -> Result<(), Error> {
    room.check_scope(units.scope)?;
    let original = fixed.binding();
    let context = original.context();
    let mut workspace = TurnWorkspace::<3>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    plan.insert(original.state()).expect("Nest owner");
    plan.acquire(TurnMode::Slow, |held| {
        // The typed custody proves the unchanged path. Ending needs only its
        // retained logical position, including after admission has closed.
        fixed.check(held.access(original.state()).expect("Nest"))?;
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("original owners");
        let (binding, _) = units.live(unit)?;
        if binding.memory.context() != Some(context) {
            return Err(Error::State);
        }
        room.cancel_ready(unit)?;
        units
            .begin_end(unit, End::Cancelled)
            .expect("original live Unit");
        Ok(())
    })?
}

pub fn finish_end(units: &UnitPool, room: &Room, unit: UnitId) -> Result<(), Error> {
    room.check_scope(units.scope)?;
    #[cfg(target_arch = "riscv64")]
    super::fault::settle_ending(units, room, unit)?;
    let (memory, space) = units.state.acquire(|units| {
        Ok::<_, unit::Error>(units.binding(unit)?.map_or((None, None), |binding| {
            (
                binding.memory.reference().map(ExecutionRef::binding),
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
            if let ExecutionMemory::Context { reference, .. } = binding.memory {
                let nest = memory.expect("bound Unit retains its original Nest");
                assert_eq!(reference.context(), nest.context());
                held.access(nest.state())
                    .expect("original Nest protection")
                    .release(reference.context(), unit, reference.position())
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
