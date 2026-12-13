//! Finish the exact Unit after Room has released the admission.

use crate::cross::continuation::{UnitPool, with_unit_room};
use crate::{
    basis::{
        cage,
        nest::{self, Seat},
        room::{self, Room},
        unit::{self, End, ExecutionMemory, UnitId},
    },
    utils::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

use super::settlement_nodes;
use crate::cross::fault::{RetirementError, settle_ending};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Gone,
    UnitNotLive,
    UnitNotEnding,
    Protection,
    State,
    Unit(unit::Error),
    Room(room::Error),
    Nest(nest::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Acquire(error),
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Protection,
        }
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Gone => Self::Gone,
            unit::Error::NotLive => Self::UnitNotLive,
            unit::Error::NotEnding => Self::UnitNotEnding,
            other => Self::Unit(other),
        }
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Acquire(error) => error.into(),
            room::Error::Busy => Self::Busy,
            room::Error::Gone => Self::Gone,
            room::Error::State => Self::State,
            other => Self::Room(other),
        }
    }
}

impl From<nest::Error> for Error {
    fn from(error: nest::Error) -> Self {
        Self::Nest(error)
    }
}

impl From<RetirementError> for Error {
    fn from(error: RetirementError) -> Self {
        match error {
            RetirementError::State => Self::State,
            RetirementError::Busy => Self::Busy,
            RetirementError::Acquire(error) => error.into(),
            RetirementError::Unit(error) => error.into(),
            RetirementError::Nest(error) => error.into(),
        }
    }
}

/// Select cancellation for a dormant Unit with an abandonable continuation.
/// A retained continuation requires its own authorized Stop.
/// Finish and reap a cancelled Unit separately.
pub fn stop_dormant(units: &UnitPool, room: &Room, unit: UnitId) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        if room.admitted(unit) || units.has_continuation(unit)? {
            return Err(Error::Busy);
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
    fixed: &crate::cross::custody::fixed::Custody<'_, '_>,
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

/// Observe one exact generation. A Stop can release a Ready admission
/// without a further Leave. Only Ended or the joint FinishEnd commit
/// releases the stack and execution Seat. A missing generation is not proof.
pub(crate) fn finish_if_ending(units: &UnitPool, room: &Room, unit: UnitId) -> Result<bool, Error> {
    room.check_scope(units.scope)?;
    match units.lifecycle(unit)? {
        unit::Lifecycle::Living => Ok(false),
        unit::Lifecycle::Ending => finish_end(units, room, unit).map(|()| true),
        unit::Lifecycle::Ended(_) => Ok(true),
    }
}

pub fn finish_end(units: &UnitPool, room: &Room, unit: UnitId) -> Result<(), Error> {
    room.check_scope(units.scope)?;
    settle_ending(units, room, unit)?;
    let (memory, space) = units.state.acquire(|units| {
        Ok::<_, unit::Error>(units.binding(unit)?.map_or((None, None), |binding| {
            (
                binding.memory.reference().map(Seat::binding),
                binding.cage.as_ref().map(cage::Binding::reference),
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
        // continuation, and releases its one recoverable Seat.
        let binding = unsafe { units.finish_end(unit) }?;
        if let Some(binding) = binding {
            if let ExecutionMemory::Context { reference, .. } = binding.memory {
                let nest = memory.expect("bound Unit retains its original Nest");
                assert_eq!(reference.context(), nest.context());
                held.access(nest.state())
                    .expect("original Nest protection")
                    .release_execution(reference, unit)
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
