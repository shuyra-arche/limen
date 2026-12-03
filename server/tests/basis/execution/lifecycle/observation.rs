//! An accepted observation outlives its holding while observing exact Ended.

use super::{dispatch, execution, finish};
use limen_server::{
    basis::{
        pend::{DirectSlot, HoldingAccess},
        sign::{UnitWait, UnitWaitOutcome},
        unit::{End, Error as UnitError, ObserverStorage, UnitPermit, UnitRecord, UnitRights},
    },
    cross::execution::{
        self as handoff, Current, Error, KernelBinding, UnitWaitProgress, UnitWaitProgress::*,
    },
    metal::sync::treaty::{TurnLock, TurnMode::Fast},
};

static SOURCE: UnitWait = UnitWait::new();
static WRONG: UnitWait = UnitWait::new();
static INPUT: TurnLock<Option<HoldingAccess<UnitPermit>>> = TurnLock::new(None);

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
    let permit = INPUT.acquire(|slot| slot.unwrap()).unwrap();
    match unsafe { current.wait_unit(&SOURCE, permit) } {
        Ok(UnitWaitOutcome::Event) => 1,
        Ok(UnitWaitOutcome::Cancelled) => 2,
        Err(Error::Denied) => 3,
        other => panic!("unexpected wait result {other:?}"),
    }
}

fn close_observer(terminal: bool) {
    static INSPECT: [DirectSlot<UnitPermit>; 2] = [const { DirectSlot::new() }; 2];
    static STOP: [DirectSlot<UnitPermit>; 2] = [const { DirectSlot::new() }; 2];
    let runtime = execution();
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let subject = unsafe { handoff::create(units, dormant) }.unwrap();
    let (inspect, _) = units
        .issue_permit(
            subject,
            UnitRights::INSPECT,
            &INSPECT[usize::from(terminal)],
            Fast,
        )
        .unwrap();
    INPUT.acquire(|slot| *slot = Some(inspect)).unwrap();
    // This listener holds only resident locators and no owed stack cleanup.
    let observer = unsafe { handoff::create_stoppable(units, listener) }.unwrap();
    let (stop, _) = units
        .issue_permit(
            observer,
            UnitRights::STOP,
            &STOP[usize::from(terminal)],
            Fast,
        )
        .unwrap();
    let admission = handoff::submit(units, room, observer).unwrap();
    let parked = dispatch(observer);
    let service = || handoff::service_unit_wait(units, room, dispatchers, subject, &SOURCE);
    let stop_wait = |source| {
        handoff::stop_unit_wait_with_permit(units, room, subject, &SOURCE, admission, source, Fast)
    };
    assert_eq!(stop_wait(inspect), Err(Error::Denied));
    if terminal {
        assert_eq!(stop_wait(stop), Ok(handoff::Stop::Selected));
        assert_eq!(stop_wait(stop), Ok(handoff::Stop::Ending));
        assert_eq!(handoff::finish_end(units, room, observer), Err(Error::Busy));
    } else {
        handoff::withdraw_unit_wait(units, room, subject, &SOURCE, observer, admission).unwrap();
    }
    assert_eq!(service(), Ok(AwaitLeave));
    handoff::vacate(units, room, dispatchers, parked).unwrap();
    assert_eq!(service(), Ok(Settled));
    assert_eq!(
        handoff::enter(units, room, dispatchers, runtime.terminal),
        Ok(None)
    );
    if terminal {
        assert_eq!(stop_wait(stop), Ok(handoff::Stop::Ending));
        handoff::finish_end(units, room, observer).unwrap();
        assert_eq!(stop_wait(stop), Ok(handoff::Stop::Ended));
        assert_eq!(units.reap(observer), Ok(End::Cancelled));
    } else {
        handoff::submit(units, room, observer).unwrap();
        finish(observer, dispatch(observer), 2);
        assert_eq!(units.reap(observer), Ok(End::Returned { value: 2 }));
    }
    stop.release().unwrap();
    inspect.release().unwrap();
    handoff::stop_dormant(units, room, subject).unwrap();
    handoff::finish_end(units, room, subject).unwrap();
    assert_eq!(units.reap(subject), Ok(End::Cancelled));
}

fn wait_on_self(current: &mut Current) -> u64 {
    let inspect = INPUT.acquire(|slot| slot.unwrap()).unwrap();
    assert_eq!(
        unsafe { current.wait_unit(&WRONG, inspect) },
        Ok(UnitWaitOutcome::Cancelled)
    );
    20
}

fn simultaneous_observers() {
    static OWN: DirectSlot<UnitPermit> = DirectSlot::new();
    static PEER: DirectSlot<UnitPermit> = DirectSlot::new();
    let runtime = execution();
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let subject = unsafe { handoff::create(units, wait_on_self) }.unwrap();
    let peer = unsafe { handoff::create(units, listener) }.unwrap();
    let (own, revoke) = units
        .issue_permit(subject, UnitRights::INSPECT, &OWN, Fast)
        .unwrap();
    let (other, _) = units
        .issue_permit(subject, UnitRights::INSPECT, &PEER, Fast)
        .unwrap();
    for (unit, inspect) in [(subject, own), (peer, other)] {
        INPUT.acquire(|slot| *slot = Some(inspect)).unwrap();
        handoff::submit(units, room, unit).unwrap();
        handoff::vacate(units, room, dispatchers, dispatch(unit)).unwrap();
    }
    let service = |wait| handoff::service_unit_wait(units, room, dispatchers, subject, wait);
    assert_eq!(service(&WRONG), Ok(Armed));
    assert_eq!(service(&SOURCE), Ok(Armed));
    own.release().unwrap();
    other.release().unwrap();
    revoke.revoke().unwrap();
    assert_eq!(service(&SOURCE), Ok(Armed));
    assert_eq!(service(&WRONG), Ok(Settled));
    assert_eq!(service(&WRONG), Ok(Idle));
    assert_eq!(service(&SOURCE), Ok(Armed));
    finish(subject, dispatch(subject), 20);
    assert_eq!(units.reap(subject), Err(UnitError::Inspected));
    assert_eq!(service(&SOURCE), Ok(Settled));
    assert_eq!(units.reap(subject), Ok(End::Returned { value: 20 }));
    finish(peer, dispatch(peer), 1);
    assert_eq!(units.reap(peer), Ok(End::Returned { value: 1 }));
}

pub(super) fn check() {
    simultaneous_observers();
    close_observer(false);
    close_observer(true);
    static ROOT: [DirectSlot<UnitPermit>; 2] = [const { DirectSlot::new() }; 2];
    static CHILD: [DirectSlot<UnitPermit>; 2] = [const { DirectSlot::new() }; 2];
    static DENIED: DirectSlot<UnitPermit> = DirectSlot::new();

    let runtime = execution();
    let units = &runtime.units;
    let room = &runtime.room;
    let dispatchers = &runtime.dispatchers;
    for (i, expected) in [UnitWaitOutcome::Event, UnitWaitOutcome::Cancelled]
        .into_iter()
        .enumerate()
    {
        let subject = unsafe { handoff::create(units, dormant) }.unwrap();
        let (root, revoker) = units
            .issue_permit(subject, UnitRights::INSPECT, &ROOT[i], Fast)
            .unwrap();
        let (child, _) = units
            .derive_permit(root, &CHILD[i], UnitRights::INSPECT, Fast)
            .unwrap();

        if i == 0 {
            let (no_inspect, _) = units
                .issue_permit(subject, UnitRights::STOP, &DENIED, Fast)
                .unwrap();
            INPUT.acquire(|slot| *slot = Some(no_inspect)).unwrap();
            let refused = unsafe { handoff::create(units, listener) }.unwrap();
            handoff::submit(units, room, refused).unwrap();
            finish(refused, dispatch(refused), 3);
            units.reap(refused).unwrap();
            no_inspect.release().unwrap();
        }

        INPUT.acquire(|slot| *slot = Some(child)).unwrap();
        let observer = unsafe { handoff::create(units, listener) }.unwrap();
        handoff::submit(units, room, observer).unwrap();
        let parked = dispatch(observer);
        let service = |wait: &UnitWait| -> Result<UnitWaitProgress, Error> {
            handoff::service_unit_wait(units, room, dispatchers, subject, wait)
        };
        assert_eq!(service(&WRONG), Ok(Idle));
        assert_eq!(
            handoff::service_unit_wait(units, room, dispatchers, observer, &SOURCE),
            Err(Error::Gone)
        );
        assert_eq!(service(&SOURCE), Ok(Armed));
        handoff::stop_dormant(units, room, subject).unwrap();
        assert_eq!(service(&SOURCE), Ok(Armed)); // Ending is not yet observable.

        root.release().unwrap();
        child.release().unwrap();
        if expected == UnitWaitOutcome::Cancelled {
            // The registered child must recheck the revoked ancestor.
            revoker.revoke().unwrap();
        }
        handoff::finish_end(units, room, subject).unwrap();
        assert_eq!(units.reap(subject), Err(UnitError::Inspected));
        assert_eq!(service(&SOURCE), Ok(AwaitLeave));
        if expected == UnitWaitOutcome::Event {
            // Revocation after Resolve cannot replace the original Event.
            revoker.revoke().unwrap();
        }
        assert_eq!(units.reap(subject), Err(UnitError::Inspected));
        handoff::vacate(units, room, dispatchers, parked).unwrap();
        assert_eq!(service(&SOURCE), Ok(Settled));
        assert_eq!(service(&SOURCE), Ok(Idle));
        assert_eq!(units.reap(subject), Ok(End::Cancelled));

        // Reclaiming the subject before redispatch cannot retarget the saved result.
        let value = if expected == UnitWaitOutcome::Event {
            1
        } else {
            2
        };
        finish(observer, dispatch(observer), value);
        assert_eq!(units.reap(observer), Ok(End::Returned { value }));
    }
}
