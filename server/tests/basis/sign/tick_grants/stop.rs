//! A Park keeps its accepted LISTEN use through withdrawal, STOP and native Vacate.
use super::{dispatch, finish, service, vacate};
use core::mem::MaybeUninit;
use guest::execution::Resident;
use limen_server::{
    basis::{
        pend::{self, BranchRevoker, DirectSlot, HoldingAccess},
        room::Occupancy,
        sign::{SignPermit, SignRights, Tick, TickGrants, TickOutcome},
        unit::{End, UnitPermit, UnitRights},
    },
    cross::execution::{self, Current, Error, Stop},
    metal::sync::treaty::{TurnLock, TurnMode::Slow},
};

static mut GRANTS: TickGrants<2> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<1, Occupancy>> = MaybeUninit::uninit();
static ROOT: DirectSlot<SignPermit> = DirectSlot::new();

fn tick() -> &'static Tick<1, Occupancy> {
    unsafe { (&*(&raw const TICK)).assume_init_ref() }
}
static WRONG: Tick<1, Occupancy> = Tick::new();
static LISTEN: DirectSlot<SignPermit> = DirectSlot::new();
static STOP: DirectSlot<UnitPermit> = DirectSlot::new();
static SOURCE: TurnLock<Option<HoldingAccess<SignPermit>>> = TurnLock::new(None);

fn listen(current: &mut Current) -> u64 {
    let source = SOURCE.acquire(Option::take).unwrap().unwrap();
    match unsafe { current.wait_tick_with_permit(tick(), source) }.unwrap() {
        TickOutcome::Cancelled => 1,
        TickOutcome::Event => 2,
        other => panic!("unexpected resumed Tick outcome {other:?}"),
    }
}

fn retained(role: &BranchRevoker) {
    assert_eq!(
        LISTEN.reclaim(role.branch_id(), Slow),
        Err(pend::Error::References)
    );
}

fn run(
    runtime: &'static Resident,
    producer: HoldingAccess<SignPermit>,
    source: HoldingAccess<SignPermit>,
    role: BranchRevoker,
    stop: bool,
    already_left: bool,
) {
    let (units, room) = (&runtime.units, &runtime.room);
    let unit = unsafe { execution::create_stoppable(units, listen) }.unwrap();
    let (controller, control_role) = units
        .issue_permit(unit, UnitRights::STOP, &STOP, Slow)
        .unwrap();
    SOURCE.acquire(|slot| *slot = Some(source)).unwrap();
    let admission = execution::submit(units, room, unit).unwrap();
    let original = dispatch(runtime, unit);
    assert_eq!(original.admission(), admission);
    // Losing the installing holding does not cancel the already accepted use.
    source.release().unwrap();
    retained(&role);
    if already_left {
        vacate(runtime, original);
    } else {
        tick().raise_with_permit(producer, Slow).unwrap();
        assert_eq!(service(runtime, tick()), 0);
        assert!(tick().lower_with_permit(producer, Slow).unwrap());
        // Revocation after the selected Event cannot overwrite it or release
        // the observation before its actual departure.
        role.revoke().unwrap();
        retained(&role);
    }
    if stop {
        assert_eq!(
            execution::stop_tick_with_permit(units, room, controller, &WRONG, Slow),
            Err(Error::Gone)
        );
        assert_eq!(
            execution::stop_tick_with_permit(units, room, controller, tick(), Slow),
            Ok(Stop::Selected)
        );
        assert_eq!(
            execution::stop_tick_with_permit(units, room, controller, tick(), Slow),
            Ok(Stop::Ending)
        );
        assert_eq!(execution::finish_end(units, room, unit), Err(Error::Busy));
    } else {
        assert_eq!(
            execution::withdraw_tick(units, room, &WRONG, unit, admission),
            Err(Error::Gone)
        );
        execution::withdraw_tick(units, room, tick(), unit, admission).unwrap();
        execution::withdraw_tick(units, room, tick(), unit, admission).unwrap();
        assert_eq!(execution::submit(units, room, unit), Err(Error::Busy));
    }
    if !already_left {
        assert_eq!(service(runtime, tick()), 0);
        retained(&role);
        vacate(runtime, original);
    }
    retained(&role);
    assert_eq!(service(runtime, tick()), 1);
    assert_eq!(service(runtime, tick()), 0);
    LISTEN.reclaim(role.branch_id(), Slow).unwrap();
    if stop {
        execution::finish_end(units, room, unit).unwrap();
        assert_eq!(units.reap(unit), Ok(End::Cancelled));
    } else {
        assert_eq!(execution::stop_dormant(units, room, unit), Err(Error::Busy));
        let next = execution::submit(units, room, unit).unwrap();
        assert_ne!(next, admission);
        let expected = if already_left { 1 } else { 2 };
        finish(runtime, unit, expected);
    }
    controller.release().unwrap();
    STOP.reclaim(control_role.branch_id(), Slow).unwrap();
}

pub(super) fn check(runtime: &'static Resident) {
    // Install the original two-position grant inventory before dispatching a listener.
    unsafe { (&mut *(&raw mut TICK)).write(Tick::with_grants(&mut *(&raw mut GRANTS))) };
    let (id, producer, original) = tick().create_tick(SignRights::ALL, &ROOT, Slow).unwrap();
    for stop in [false, true] {
        for already_left in [false, true] {
            let (listen, role) = tick()
                .derive_permit(producer, &LISTEN, SignRights::LISTEN, Slow)
                .unwrap();
            run(runtime, producer, listen, role, stop, already_left);
            tick().collect_grants(id, 2).unwrap();
        }
    }
    producer.release().unwrap();
    tick().collect_grants(id, 2).unwrap();
    tick().retire_tick(id).unwrap();
    ROOT.reclaim(original.branch_id(), Slow).unwrap();
}
