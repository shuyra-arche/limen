//! Retire genuine off-CPU stacks after their only funded window closes.

use super::*;
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::charge::FundError;
use limen_server::cross::occupancy::charge::Reason as FundReason;
use limen_server::cross::occupancy::charge::entry as charge_entry;
use limen_server::cross::occupancy::stop as execution_stop;
use limen_server::cross::occupancy::stop::Error as StopError;
use limen_server::cross::occupancy::stop::{FundedStackRelease, Stop};
use limen_server::cross::park::deadline as funded_deadlines;
use limen_server::cross::participation::funded;
use limen_server::{
    basis::{
        pend::{HoldingAccess, HoldingSlot, RootSupply},
        unit::{Lifecycle, UnitPermit, UnitRights},
    },
    utils::sync::treaty::TurnMode::Slow,
};

static CONTROL: [HoldingSlot<UnitPermit>; 3] = [const { HoldingSlot::new() }; 3];
static NO_STOP: HoldingSlot<UnitPermit> = HoldingSlot::new();
static KEEP_RUNNING: AtomicUsize = AtomicUsize::new(0);

fn interrupted(current: &mut Current) -> u64 {
    let local = local_for(current.processor());
    let clock = local.counter().clock();
    // The assembly loop and caller own only shared static references and scalars.
    unsafe {
        native_work(
            local.entered.as_ptr(),
            local.entered.as_ptr(),
            KEEP_RUNNING.as_ptr(),
            clock.sample().unwrap().count() + 3 * clock.frequency().get(),
            local.overlap.as_ptr(),
            local.spans.as_ptr(),
        )
    }
}

fn wait(current: &mut Current) -> u64 {
    let local = local_for(current.processor());
    let clock = local.counter().clock();
    let target = local.closes.load(Relaxed) as u64 - clock.frequency().get() / 4;
    // The result has no user cleanup. Both the waiter and the Capacity loser
    // keep their stacks until the dispatcher explicitly proves this property.
    let _result = unsafe { current.wait_until(local.sign(), clock.deadline(target)) };
    panic!("the final window cannot dispatch the parked waiter")
}

pub(super) fn check(index: usize, old: FundId, fund: FundId, shuts: u64) -> (Duration, Occupancy) {
    let execution = execution();
    let (units, room, dispatchers) = (&execution.units, &execution.room, &execution.dispatchers);
    let local = &LOCALS[index];
    let counter = local.counter();
    let clock = counter.clock();
    local.closes.store(shuts as usize, Relaxed);
    let span = (&raw const limen_test_shared_fund_begin).addr()
        ..(&raw const limen_test_shared_fund_end).addr();
    let entry = if index == 0 { interrupted } else { wait };
    let unit = unsafe {
        limen_server::cross::founding::create_funded(units, room, fund, entry, span.clone())
    }
    .unwrap();
    admission::submit(units, room, unit).unwrap();
    static FUNDED_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
    let (_home, unit_object) = FUNDED_HOME[index].publish(units, unit);
    let (control, role) = unit_object
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(unit_material::supply(), &CONTROL[index]),
            Slow,
        )
        .unwrap();
    let contender = (index == 1).then(|| {
        let other =
            unsafe { limen_server::cross::founding::create_funded(units, room, fund, wait, span) }
                .unwrap();
        admission::submit(units, room, other).unwrap();
        static CONTENDER_HOME: UnitHome = UnitHome::new();
        let (_home, other_object) = CONTENDER_HOME.publish(units, other);
        let (control, role) = other_object
            .issue_permit(
                units,
                UnitRights::STOP,
                RootSupply::new(unit_material::supply(), &CONTROL[2]),
                Slow,
            )
            .unwrap();
        (other, control, role, other_object)
    });
    let period = room.funded_period(dispatchers, fund).unwrap();
    let enter = || {
        charge_entry::enter_funded(
            units,
            room,
            dispatchers,
            execution.terminal,
            fund,
            local.sign(),
        )
    };
    let stop = |id, release, permit: HoldingAccess<UnitPermit>| {
        execution_stop::stop_funded_ready_with_permit(
            units,
            room,
            dispatchers,
            id,
            release,
            permit,
            Slow,
        )
    };
    let proof = |original| {
        if index == 0 {
            unsafe { FundedStackRelease::interrupted(original) }
        } else {
            unsafe { FundedStackRelease::deadline(original) }
        }
    };
    let first = enter().unwrap().unwrap();
    assert_eq!(first.unit(), unit);
    funded::begin_fund_detach(room, fund).unwrap();
    assert_eq!(stop(fund, proof(first), control), Err(StopError::Busy));
    assert_eq!(dispatchers.pending_leave(), Ok(Some(first)));
    let paid = settle(execution, fund, first, counter);
    let denied = contender.as_ref().map(|(other, other_control, _, _)| {
        // The first deadline still owns the only registration.
        assert_eq!(stop(fund, proof(first), control), Err(StopError::Busy));
        let next = enter().unwrap().unwrap();
        assert_eq!(next.unit(), *other);
        let last = settle(execution, fund, next, counter);
        assert_eq!(last.spent, paid.spent + last.evidence.maximum);
        assert_eq!(stop(fund, proof(next), control), Err(StopError::Gone));
        assert_eq!(
            stop(fund, FundedStackRelease::unentered(next), *other_control),
            Err(StopError::Busy)
        );
        (next, last.spent)
    });
    if index == 0 {
        assert_eq!(enter(), Err(FundError::Execution(FundReason::Budget)));
        let (submit, branch) = unit_object
            .issue_permit(
                units,
                UnitRights::SUBMIT,
                RootSupply::new(unit_material::supply(), &NO_STOP),
                Slow,
            )
            .unwrap();
        assert_eq!(stop(fund, proof(first), submit), Err(StopError::Denied));
        submit.release().unwrap();
        unit_material::roots::discover(&unit_object, unit_material::supply(), branch.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    while clock.sample().unwrap().count() <= shuts {
        spin_loop();
    }
    let closed = funded::advance_funded_period(room, dispatchers, fund, period).unwrap();
    let spent = denied.map_or(paid.spent, |(_, spent)| spent);
    assert_eq!(closed.spent, spent);
    assert!(room.funded_period(dispatchers, fund).is_err());
    if index == 1 {
        // The accepted wait becomes Ready only when Sign actually settles
        // it after final close. The Capacity continuation is already Ready.
        assert_eq!(stop(fund, proof(first), control), Err(StopError::Busy));
        drain(local, fund);
    }
    assert_eq!(stop(old, proof(first), control), Err(StopError::Gone));
    assert_eq!(
        stop(fund, proof(LOCALS[1 - index].first()), control),
        Err(StopError::Gone)
    );
    assert_eq!(
        stop(fund, proof(local.first()), control),
        Err(StopError::Gone)
    );
    assert_eq!(
        execution_stop::stop_with_permit(units, room, control, Slow),
        Err(StopError::Busy)
    );
    let wrong_kind = if index == 0 {
        unsafe { FundedStackRelease::deadline(first) }
    } else {
        unsafe { FundedStackRelease::interrupted(first) }
    };
    assert_eq!(stop(fund, wrong_kind, control), Err(StopError::Busy));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert!(matches!(
        funded::detach_fund(room, dispatchers, fund, local.sign()),
        Err(FundError::Execution(FundReason::Busy))
    ));
    assert_eq!(stop(fund, proof(first), control), Ok(Stop::Selected));
    ending::finish_end(units, room, unit).unwrap();
    control.release().unwrap();
    assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
    unit_material::roots::discover(&unit_object, unit_material::supply(), role.pend_id())
        .reclaim(Slow)
        .unwrap();
    if let Some((other, other_control, role, other_object)) = contender {
        let next = denied.unwrap().0;
        assert_eq!(stop(fund, proof(next), other_control), Ok(Stop::Selected));
        ending::finish_end(units, room, other).unwrap();
        other_control.release().unwrap();
        assert_eq!(other_object.reap(units, Slow), Ok(End::Cancelled));
        unit_material::roots::discover(&other_object, unit_material::supply(), role.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    assert_eq!(
        room.closed_funded_period(dispatchers, fund, period)
            .unwrap(),
        closed
    );
    (spent, first)
}

pub(super) fn reuse(index: usize, old: FundId, fund: FundId, original: Occupancy) {
    let execution = execution();
    let (units, room, dispatchers) = (&execution.units, &execution.room, &execution.dispatchers);
    let local = &LOCALS[index];
    let span = (&raw const limen_test_shared_fund_begin).addr()
        ..(&raw const limen_test_shared_fund_end).addr();
    let unit = unsafe {
        limen_server::cross::founding::create_funded(units, room, fund, |_| RETURNED, span)
    }
    .unwrap();
    assert_ne!(unit, original.unit());
    static UNIT_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
    let (_home, unit_object) = UNIT_HOME[index].publish(units, unit);
    let (control, role) = unit_object
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(unit_material::supply(), &CONTROL[index]),
            Slow,
        )
        .unwrap();
    admission::submit(units, room, unit).unwrap();
    for id in [old, fund] {
        assert_eq!(
            execution_stop::stop_funded_ready_with_permit(
                units,
                room,
                dispatchers,
                id,
                FundedStackRelease::unentered(original),
                control,
                Slow
            ),
            Err(StopError::Gone)
        );
    }
    funded::begin_fund_detach(room, fund).unwrap();
    let next = charge_entry::enter_funded(
        units,
        room,
        dispatchers,
        execution.terminal,
        fund,
        local.sign(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(next.unit(), unit);
    let paid = settle(execution, fund, next, local.counter());
    ending::finish_end(units, room, unit).unwrap();
    control.release().unwrap();
    assert_eq!(
        unit_object.reap(units, Slow),
        Ok(End::Returned { value: RETURNED })
    );
    unit_material::roots::discover(&unit_object, unit_material::supply(), role.pend_id())
        .reclaim(Slow)
        .unwrap();
    // This short entry returned while its original stop comparison was still
    // armed. The owner must settle that effect before releasing the timer.
    drain(local, fund);
    let detached = funded::detach_fund(room, dispatchers, fund, local.sign()).unwrap();
    assert_eq!(
        core::ptr::from_mut(detached.comparator).cast::<()>(),
        local.timer.get().cast::<()>(),
        "Fund must return the original resident provider",
    );
    assert!(detached.comparator.pending_effect().unwrap().is_none());
    assert!(detached.comparator.confirmed_deadline().unwrap().is_none());
    assert_eq!(detached.periods[0].settlement().unwrap().spent, paid.spent);
}

fn drain(local: &'static Local, fund: FundId) {
    let execution = execution();
    let (room, dispatchers) = (&execution.room, &execution.dispatchers);
    loop {
        match funded_deadlines::service_funded_deadlines(
            room,
            dispatchers,
            fund,
            local.sign(),
            NonZeroUsize::MIN,
        ) {
            Ok(DeadlineProgress::Idle) => break,
            Ok(DeadlineProgress::Recheck) => continue,
            Err(FundError::Timer(error)) if error.native::<Failure>() == Some(Failure::Busy) => {
                continue;
            }
            Ok(DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt) => receive_idle(local),
            Err(error) => panic!("final Sign service: {error:?}"),
        }
    }
}
