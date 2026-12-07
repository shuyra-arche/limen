//! An accepted observation outlives its holding while observing exact Ended.

use super::{dispatch, execution, finish};
use core::num::NonZeroUsize;
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        pend::{HoldingAccess, HoldingSlot, RootSupply},
        sign::{Tick, WaitOutcome, WaitResult},
        unit::{
            End, Error as UnitError, ObserverStorage, UnitId, UnitPermit, UnitRecord, UnitRights,
        },
    },
    cross::{
        execution::Error,
        park::{self as handoff, WaitProgress, WaitSet, WaitSource},
    },
    metal::sync::treaty::{TurnLock, TurnMode::Fast},
};

type Completion = WaitSet<1, 1>;
static SOURCE: Completion = WaitSet::new();
static PEER: Completion = WaitSet::new();
static INPUT: TurnLock<Option<(UnitId, HoldingAccess<UnitPermit>)>> = TurnLock::new(None);

const QUIET: WaitProgress = WaitProgress {
    settled: 0,
    recheck: false,
};
const AWAIT_LEAVE: WaitProgress = WaitProgress {
    settled: 0,
    recheck: true,
};
const SETTLED: WaitProgress = WaitProgress {
    settled: 1,
    recheck: false,
};

fn supply_source(unit: UnitId, permit: HoldingAccess<UnitPermit>) {
    INPUT.acquire(|slot| *slot = Some((unit, permit))).unwrap();
}

fn unit_source() -> WaitSource<'static> {
    let (unit, permit) = INPUT.acquire(|slot| slot.unwrap()).unwrap();
    WaitSource::Unit {
        unit,
        permit: permit.into(),
    }
}

fn service(set: &Completion) -> WaitProgress {
    let runtime = execution();
    handoff::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        set,
        NonZeroUsize::MIN,
    )
    .unwrap()
}

pub(super) fn supply(records: &mut [UnitRecord<KernelBinding>; 4]) {
    static mut POSITIONS: [ObserverStorage<2>; 4] = [const { ObserverStorage::new() }; 4];
    // Before establishment, each Unit slot gets its own independent quota.
    for (record, slots) in records
        .iter_mut()
        .zip(unsafe { &mut *(&raw mut POSITIONS) })
    {
        assert!(record.supply_observers(slots).is_ok());
    }
}

fn dormant(_: &mut Current) -> u64 {
    panic!("dormant subject dispatched")
}

fn listener(current: &mut Current) -> u64 {
    match unsafe { current.wait_any(&SOURCE, &[unit_source()]) } {
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(0),
        }) => 1,
        Ok(WaitResult {
            outcome: WaitOutcome::Cancelled,
            ..
        }) => 2,
        Err(Error::Denied) => 3,
        other => panic!("unexpected wait result {other:?}"),
    }
}

fn close_observer(terminal: bool) {
    static INSPECT: [HoldingSlot<UnitPermit>; 2] = [const { HoldingSlot::new() }; 2];
    static STOP: [HoldingSlot<UnitPermit>; 2] = [const { HoldingSlot::new() }; 2];
    let runtime = execution();
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let subject = unsafe { limen_server::cross::founding::create(units, dormant) }.unwrap();
    static SUBJECT_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
    let (_home, subject_object) = SUBJECT_HOME[usize::from(terminal)].publish(units, subject);
    let (inspect, _) = subject_object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(
                super::unit_material::supply(),
                &INSPECT[usize::from(terminal)],
            ),
            Fast,
        )
        .unwrap();
    supply_source(subject, inspect);
    // This listener holds only resident locators and no owed stack cleanup.
    let observer =
        unsafe { limen_server::cross::founding::create_stoppable(units, listener) }.unwrap();
    static OBSERVER_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
    let (_home, observer_object) = OBSERVER_HOME[usize::from(terminal)].publish(units, observer);
    let (stop, _) = observer_object
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(super::unit_material::supply(), &STOP[usize::from(terminal)]),
            Fast,
        )
        .unwrap();
    let admission = admission::submit(units, room, observer).unwrap();
    let parked = dispatch(observer);
    let stop_wait =
        |source| handoff::stop_wait_with_permit(units, room, &SOURCE, admission, source, Fast);
    assert_eq!(stop_wait(inspect), Err(Error::Denied));
    if terminal {
        assert_eq!(
            handoff::stop_wait_with_permit(units, room, &PEER, admission, stop, Fast),
            Err(Error::Gone)
        );
        assert_eq!(
            stop_wait(stop),
            Ok(limen_server::cross::occupancy::stop::Stop::Selected)
        );
        assert_eq!(
            stop_wait(stop),
            Ok(limen_server::cross::occupancy::stop::Stop::Ending)
        );
        assert_eq!(
            ending::finish_end(units, room, observer),
            Err(EndingError::Busy)
        );
    } else {
        handoff::withdraw_wait(units, room, &SOURCE, observer, admission).unwrap();
    }
    assert_eq!(service(&SOURCE), AWAIT_LEAVE);
    occupancy_leave::vacate(units, room, dispatchers, parked).unwrap();
    assert_eq!(service(&SOURCE), SETTLED);
    assert_eq!(
        occupancy_entry::enter(units, room, dispatchers, runtime.terminal),
        Ok(None)
    );
    if terminal {
        assert_eq!(
            stop_wait(stop),
            Ok(limen_server::cross::occupancy::stop::Stop::Ending)
        );
        ending::finish_end(units, room, observer).unwrap();
        assert_eq!(
            stop_wait(stop),
            Ok(limen_server::cross::occupancy::stop::Stop::Ended)
        );
        assert_eq!(observer_object.reap(units, Fast), Ok(End::Cancelled));
    } else {
        admission::submit(units, room, observer).unwrap();
        finish(observer, dispatch(observer), 2);
        assert_eq!(
            observer_object.reap(units, Fast),
            Ok(End::Returned { value: 2 })
        );
    }
    stop.release().unwrap();
    inspect.release().unwrap();
    ending::stop_dormant(units, room, subject).unwrap();
    ending::finish_end(units, room, subject).unwrap();
    assert_eq!(subject_object.reap(units, Fast), Ok(End::Cancelled));
    super::unit_roots::discover(
        &subject_object,
        super::unit_material::supply(),
        inspect.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
    super::unit_roots::discover(
        &observer_object,
        super::unit_material::supply(),
        stop.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
}

fn wait_on_self(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&PEER, &[unit_source()]) },
        Ok(WaitResult {
            outcome: WaitOutcome::Cancelled,
            source: Some(0)
        })
    );
    20
}

fn simultaneous_observers() {
    static OWN: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static PEER_GRANT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    let runtime = execution();
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let subject = unsafe { limen_server::cross::founding::create(units, wait_on_self) }.unwrap();
    let peer = unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
    static UNIT_HOME: UnitHome = UnitHome::new();
    let (_home, subject_object) = UNIT_HOME.publish(units, subject);
    let (own, revoke) = subject_object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(super::unit_material::supply(), &OWN),
            Fast,
        )
        .unwrap();
    let (other, _) = subject_object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(super::unit_material::supply(), &PEER_GRANT),
            Fast,
        )
        .unwrap();
    for (unit, inspect) in [(subject, own), (peer, other)] {
        supply_source(subject, inspect);
        admission::submit(units, room, unit).unwrap();
        occupancy_leave::vacate(units, room, dispatchers, dispatch(unit)).unwrap();
    }
    assert_eq!(service(&PEER), QUIET);
    assert_eq!(service(&SOURCE), QUIET);
    own.release().unwrap();
    other.release().unwrap();
    revoke.revoke().unwrap();
    assert_eq!(service(&SOURCE), QUIET);
    assert_eq!(service(&PEER), SETTLED);
    assert_eq!(service(&PEER), QUIET);
    assert_eq!(service(&SOURCE), QUIET);
    finish(subject, dispatch(subject), 20);
    assert_eq!(subject_object.reap(units, Fast), Err(UnitError::Inspected));
    assert_eq!(service(&SOURCE), SETTLED);
    assert_eq!(
        subject_object.reap(units, Fast),
        Ok(End::Returned { value: 20 })
    );
    finish(peer, dispatch(peer), 1);
    assert_eq!(units.reap(peer), Ok(End::Returned { value: 1 }));
    for holding in [own, other] {
        super::unit_roots::discover(
            &subject_object,
            super::unit_material::supply(),
            holding.pend_id(),
        )
        .reclaim(Fast)
        .unwrap();
    }
}

fn already_ended() {
    static INSPECT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    let runtime = execution();
    let (units, room) = (&runtime.units, &runtime.room);
    let subject = unsafe { limen_server::cross::founding::create(units, dormant) }.unwrap();
    static UNIT_HOME: UnitHome = UnitHome::new();
    let (_home, subject_object) = UNIT_HOME.publish(units, subject);
    let (grant, _) = subject_object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(super::unit_material::supply(), &INSPECT),
            Fast,
        )
        .unwrap();
    ending::stop_dormant(units, room, subject).unwrap();
    ending::finish_end(units, room, subject).unwrap();
    supply_source(subject, grant);

    let observer = unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
    admission::submit(units, room, observer).unwrap();
    finish(observer, dispatch(observer), 1);
    assert_eq!(service(&SOURCE), QUIET);
    assert_eq!(units.reap(observer), Ok(End::Returned { value: 1 }));
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(units, grant, Fast),
        Ok(limen_server::cross::inspection::Inspection::Ended(
            limen_server::cross::inspection::ObservedEnd::Stopped
        ))
    );
    grant.release().unwrap();
    assert_eq!(subject_object.reap(units, Fast), Ok(End::Cancelled));
    super::unit_roots::discover(
        &subject_object,
        super::unit_material::supply(),
        grant.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
}

pub(super) fn check() {
    already_ended();
    simultaneous_observers();
    close_observer(false);
    close_observer(true);
    static ROOT: [HoldingSlot<UnitPermit>; 2] = [const { HoldingSlot::new() }; 2];
    static CHILD: [HoldingSlot<UnitPermit>; 2] = [const { HoldingSlot::new() }; 2];
    static DENIED: HoldingSlot<UnitPermit> = HoldingSlot::new();

    let runtime = execution();
    let units = &runtime.units;
    let room = &runtime.room;
    let dispatchers = &runtime.dispatchers;
    for (i, expected) in [WaitOutcome::Event, WaitOutcome::Cancelled]
        .into_iter()
        .enumerate()
    {
        let subject = unsafe { limen_server::cross::founding::create(units, dormant) }.unwrap();
        static UNIT_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
        let (_home, subject_object) = UNIT_HOME[i].publish(units, subject);
        let (root, revoker) = subject_object
            .issue_permit(
                units,
                UnitRights::INSPECT,
                RootSupply::new(super::unit_material::supply(), &ROOT[i]),
                Fast,
            )
            .unwrap();
        let (child, _) = units
            .derive_permit(
                root,
                super::unit_material::supply(),
                &CHILD[i],
                UnitRights::INSPECT,
                Fast,
            )
            .unwrap();

        if i == 0 {
            let (no_inspect, _) = subject_object
                .issue_permit(
                    units,
                    UnitRights::STOP,
                    RootSupply::new(super::unit_material::supply(), &DENIED),
                    Fast,
                )
                .unwrap();
            supply_source(subject, no_inspect);
            let refused =
                unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
            admission::submit(units, room, refused).unwrap();
            finish(refused, dispatch(refused), 3);
            units.reap(refused).unwrap();
            no_inspect.release().unwrap();
            super::unit_roots::discover(
                &subject_object,
                super::unit_material::supply(),
                no_inspect.pend_id(),
            )
            .reclaim(Fast)
            .unwrap();
        }

        supply_source(subject, child);
        let observer = unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
        admission::submit(units, room, observer).unwrap();
        let parked = dispatch(observer);
        assert_eq!(service(&PEER), QUIET);
        assert_eq!(service(&SOURCE), QUIET);
        ending::stop_dormant(units, room, subject).unwrap();
        assert_eq!(service(&SOURCE), QUIET); // Ending is not yet observable.

        root.release().unwrap();
        child.release().unwrap();
        if expected == WaitOutcome::Cancelled {
            // The registered child must recheck the revoked ancestor.
            revoker.revoke().unwrap();
        }
        ending::finish_end(units, room, subject).unwrap();
        assert_eq!(subject_object.reap(units, Fast), Err(UnitError::Inspected));
        assert_eq!(service(&SOURCE), AWAIT_LEAVE);
        if expected == WaitOutcome::Event {
            // Revocation after Resolve cannot replace the original Event.
            revoker.revoke().unwrap();
        }
        // Source settlement has closed its own registration. The winning
        // result still waits for the observer's original native receipt.
        assert_eq!(subject_object.reap(units, Fast), Ok(End::Cancelled));
        let replacement = unsafe { limen_server::cross::founding::create(units, dormant) }.unwrap();
        assert_ne!(replacement, subject);
        assert_eq!(service(&SOURCE), AWAIT_LEAVE);
        occupancy_leave::vacate(units, room, dispatchers, parked).unwrap();
        assert_eq!(service(&SOURCE), SETTLED);
        assert_eq!(service(&SOURCE), QUIET);

        // Reusing the subject's position cannot retarget the saved result.
        let value = if expected == WaitOutcome::Event { 1 } else { 2 };
        finish(observer, dispatch(observer), value);
        assert_eq!(units.reap(observer), Ok(End::Returned { value }));
        super::unit_derived::discover(super::unit_material::supply(), child.pend_id())
            .reclaim(Fast)
            .unwrap();
        super::unit_roots::discover(
            &subject_object,
            super::unit_material::supply(),
            root.pend_id(),
        )
        .reclaim(Fast)
        .unwrap();
        ending::stop_dormant(units, room, replacement).unwrap();
        ending::finish_end(units, room, replacement).unwrap();
        assert_eq!(units.reap(replacement), Ok(End::Cancelled));
    }
    losing_completion();
}

static MIXED: WaitSet<1, 2> = WaitSet::new();
static TICK: Tick<1> = Tick::new();

fn wait_for_tick(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&MIXED, &[unit_source(), WaitSource::Tick(&TICK)]) },
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(1)
        })
    );
    23
}

fn losing_completion() {
    static INSPECT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    let runtime = execution();
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let subject = unsafe { limen_server::cross::founding::create(units, dormant) }.unwrap();
    static UNIT_HOME: UnitHome = UnitHome::new();
    let (_home, subject_object) = UNIT_HOME.publish(units, subject);
    let (grant, _) = subject_object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(super::unit_material::supply(), &INSPECT),
            Fast,
        )
        .unwrap();
    supply_source(subject, grant);
    let observer = unsafe { limen_server::cross::founding::create(units, wait_for_tick) }.unwrap();
    admission::submit(units, room, observer).unwrap();
    let parked = dispatch(observer);
    let progress =
        || handoff::service_waits(units, room, dispatchers, &MIXED, NonZeroUsize::MIN).unwrap();
    TICK.raise().unwrap();
    assert_eq!(progress(), QUIET);
    assert_eq!(progress(), AWAIT_LEAVE);
    grant.release().unwrap();
    ending::stop_dormant(units, room, subject).unwrap();
    ending::finish_end(units, room, subject).unwrap();
    assert_eq!(subject_object.reap(units, Fast), Err(UnitError::Inspected));
    assert_eq!(progress(), AWAIT_LEAVE);
    assert_eq!(subject_object.reap(units, Fast), Ok(End::Cancelled));
    occupancy_leave::vacate(units, room, dispatchers, parked).unwrap();
    assert_eq!(progress(), SETTLED);
    finish(observer, dispatch(observer), 23);
    assert_eq!(units.reap(observer), Ok(End::Returned { value: 23 }));
    super::unit_roots::discover(
        &subject_object,
        super::unit_material::supply(),
        grant.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
}
