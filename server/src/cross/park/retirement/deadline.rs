//! Stop an exact deadline Park, retiring its original clock registration.
use crate::cross::continuation::UnitPool;
use crate::{
    basis::{
        pend::HOLDING_PINS,
        room::{Occupancy, Room},
        sign::Sign,
        unit::{End, UnitPermit, UnitRights},
    },
    cross::{
        holding::HoldingSource,
        holding::{CAGE_HOLDING_TURNS, unit::authorize},
        occupancy::stop::{Stop, prior_stop},
        park::Error,
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

/// Cancel a direct pure deadline and select Stop in the same transition.
pub fn stop_deadline_with_permit<'a, const N: usize>(
    units: &UnitPool,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    sign: &Sign<'_, N, Occupancy>,
    mode: TurnMode,
) -> Result<Stop, Error> {
    room.check_scope(units.scope)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_HOLDING_TURNS + 3 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    plan.insert(&units.state).expect("Unit");
    plan.insert(&room.state).expect("Room");
    plan.insert(&sign.deadlines).expect("original clock");
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, UnitRights::STOP)?;
        let state = held.access(&units.state).expect("Unit");
        if let Some(prior) = prior_stop(state.lifecycle(unit)?) {
            return Ok(prior);
        }
        if !state.live(unit)?.0.stoppable {
            return Err(Error::Unsupported);
        }
        let (room, deadlines) = held
            .access_pair(&room.state, &sign.deadlines)
            .expect("Room and Sign");
        let (occupancy, tock) = room.pure_wait(unit)?;
        if deadlines.observation(tock, occupancy) != Ok(None) {
            return Err(Error::Gone);
        }
        deadlines.withdraw(tock, occupancy).expect("exact deadline");
        room.release_pure_wait(occupancy, tock);
        held.access(&units.state)
            .expect("Unit")
            .begin_end(unit, End::Cancelled)
            .expect("validated live Unit");
        Ok(Stop::Selected)
    })?
}
