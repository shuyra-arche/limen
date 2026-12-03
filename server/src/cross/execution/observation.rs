//! An INSPECT-authorized direct wait for the exact observed Unit to reach Ended.

use crate::{
    basis::{
        pend::{self, MAX_DEPTH},
        room::{self, LeaveDestination, Occupancy, Room},
        sign::{UnitObservation, UnitWait, UnitWaitOutcome},
        unit::{Lifecycle, Queue, UnitId, UnitPermit, UnitRights},
    },
    cross::{HoldingSource, holding::CAGE_HOLDING_TURNS},
    metal::{
        processor::treaty::DispatchSet,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

use super::{Current, Error, UnitPool, check_dispatchers, control::authorize};

pub(super) fn wait<'a>(
    current: &Current,
    wait: &'static UnitWait,
    source: HoldingSource<'a, UnitPermit>,
) -> Result<UnitWaitOutcome, Error> {
    let running = current.running()?;
    let original = running.occupancy;
    let units = current.units;
    let room = current.room;
    if current.funded.is_some() {
        return Err(Error::Unsupported);
    }
    let source = source.discover()?;
    let mut workspace = TurnWorkspace::<{ 3 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = workspace.plan();
    source.plan(&mut plan)?;
    plan.insert(&units.state).expect("Unit pool");
    plan.insert(&room.state).expect("Room");
    plan.insert(&wait.state).expect("Sign");
    let parked = plan.acquire(TurnMode::Slow, |held| {
        let (subject, inspect) = authorize(&source, held, UnitRights::INSPECT)?;
        let pool = held.access(&units.state).expect("Unit");
        pool.check_tick_result_slot(current.unit)?;
        let (binding, context) = pool.live(current.unit)?;
        if binding.queue != Queue::Ordinary {
            return Err(Error::Unsupported);
        }
        let ended = matches!(pool.lifecycle(subject)?, Lifecycle::Ended(_));
        held.access(&room.state)
            .expect("Room")
            .check_tick_arm(original)?;
        if ended {
            return Ok(None);
        }
        if held
            .access(&units.state)
            .expect("Unit")
            .unit_observation(subject)?
            .is_some()
        {
            return Err(Error::Capacity);
        }
        let id = held
            .access(&wait.state)
            .expect("Sign")
            .prepare()
            .ok_or(Error::Capacity)?;
        let grant = inspect.prepare_use(held, id.use_target())?;
        // This is the last fallible operation. No registration, generation
        // or observation retention escapes a failed native leave request.
        held.access(&room.state)
            .expect("Room")
            .request_leave(original, LeaveDestination::Unit(id))?;
        let grant = grant.publish(held);
        held.access(&units.state)
            .expect("Unit")
            .set_unit_observation(subject, Some(UnitObservation { wait: id, grant }))
            .expect("same reserved source position");
        held.access(&wait.state).expect("Sign").arm(id, original);
        Ok(Some((id, context)))
    })??;
    let Some((id, context)) = parked else {
        return Ok(UnitWaitOutcome::Event);
    };
    unsafe { running.local.leave(original, context) };
    Ok(units
        .state
        .acquire(|units| units.take_unit_result(current.unit, id))
        .expect("resumed ordinary Executor")
        .expect("result accepted by this continuation"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitWaitProgress {
    Idle,
    Armed,
    AwaitLeave,
    Settled,
}

/// Recheck the original source, its registered INSPECT branch (including all
/// ancestors), the Tock and its target. Call periodically while Armed, including
/// after revocation. After AwaitLeave retry once Room accepts the native leave.
pub fn service_unit_wait(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    subject: UnitId,
    wait: &UnitWait,
) -> Result<UnitWaitProgress, Error> {
    check_dispatchers(room, dispatchers)?;
    dispatchers.resident_dispatcher()?;
    room.check_scope(units.scope)?;
    let Some(observation) = units
        .state
        .acquire(|units| units.unit_observation(subject))??
    else {
        return Ok(UnitWaitProgress::Idle);
    };
    let mut workspace = TurnWorkspace::<{ 3 + MAX_DEPTH }>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit");
    plan.insert(&room.state).expect("Room");
    plan.insert(&wait.state).expect("Sign");
    observation.grant.plan_admission(&mut plan)?;
    plan.acquire(TurnMode::Slow, |held| {
        let pool = held.access(&units.state).expect("Unit");
        if pool.unit_observation(subject)? != Some(observation) {
            return Err(Error::Gone);
        }
        let ended = matches!(pool.lifecycle(subject)?, Lifecycle::Ended(_));
        let (original, winner) = held
            .access(&wait.state)
            .expect("Sign")
            .original(observation.wait)
            .ok_or(Error::Gone)?;
        let result = match winner {
            Some(outcome) => outcome,
            None => {
                let candidate = match observation.grant.check_admission(held) {
                    Ok(()) if ended => UnitWaitOutcome::Event,
                    Ok(()) => return Ok(UnitWaitProgress::Armed),
                    Err(pend::Error::Revoked) => UnitWaitOutcome::Cancelled,
                    Err(error) => return Err(error.into()),
                };
                held.access(&wait.state)
                    .expect("Sign")
                    .resolve(observation.wait, candidate)
            }
        };
        let pool = held.access(&units.state).expect("Unit");
        pool.check_tick_result_slot(original.unit())?;
        match held
            .access(&room.state)
            .expect("Room")
            .settle_unit_wait(original, observation.wait)
        {
            Ok(()) => {}
            Err(room::Error::Busy) => return Ok(UnitWaitProgress::AwaitLeave),
            Err(error) => return Err(error.into()),
        }
        observation
            .grant
            .unregister(held)
            .expect("retained original INSPECT use");
        let pool = held.access(&units.state).expect("Unit");
        pool.set_unit_observation(subject, None)
            .expect("retained original Unit");
        pool.set_unit_result(original.unit(), observation.wait, result);
        held.access(&wait.state)
            .expect("Sign")
            .retire(observation.wait);
        Ok(UnitWaitProgress::Settled)
    })?
}
