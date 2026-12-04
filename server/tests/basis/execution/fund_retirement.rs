//! Retire genuine off-CPU stacks after their only funded window closes.

use super::*;
use limen_server::{
    basis::{
        pend::{DirectSlot, HoldingAccess},
        unit::{Lifecycle, UnitPermit, UnitRights},
    },
    cross::execution::{FundedStackRelease, Stop},
    metal::sync::treaty::TurnMode::Slow,
};

static CONTROL: [DirectSlot<UnitPermit>; 3] = [const { DirectSlot::new() }; 3];
static NO_STOP: DirectSlot<UnitPermit> = DirectSlot::new();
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
    let unit = unsafe { handoff::create_funded(units, room, fund, entry, span.clone()) }.unwrap();
    handoff::submit(units, room, unit).unwrap();
    let (control, role) = units
        .issue_permit(unit, UnitRights::STOP, &CONTROL[index], Slow)
        .unwrap();
    let contender = (index == 1).then(|| {
        let other = unsafe { handoff::create_funded(units, room, fund, wait, span) }.unwrap();
        handoff::submit(units, room, other).unwrap();
        let (control, role) = units
            .issue_permit(other, UnitRights::STOP, &CONTROL[2], Slow)
            .unwrap();
        (other, control, role)
    });
    let period = room.funded_period(dispatchers, fund).unwrap();
    let enter = || {
        handoff::enter_funded(
            units,
            room,
            dispatchers,
            execution.terminal,
            fund,
            local.sign(),
        )
    };
    let stop = |id, release, permit: HoldingAccess<UnitPermit>| {
        handoff::stop_funded_ready_with_permit(units, room, dispatchers, id, release, permit, Slow)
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
    handoff::begin_fund_detach(room, fund).unwrap();
    assert_eq!(stop(fund, proof(first), control), Err(Error::Busy));
    assert_eq!(dispatchers.pending_leave(), Ok(Some(first)));
    let paid = settle(execution, fund, first, counter);
    let denied = contender.as_ref().map(|(other, other_control, _)| {
        // The first deadline still owns the only registration.
        assert_eq!(stop(fund, proof(first), control), Err(Error::Busy));
        let next = enter().unwrap().unwrap();
        assert_eq!(next.unit(), *other);
        let last = settle(execution, fund, next, counter);
        assert_eq!(last.spent, paid.spent + last.evidence.maximum);
        assert_eq!(stop(fund, proof(next), control), Err(Error::Gone));
        assert_eq!(
            stop(fund, FundedStackRelease::unentered(next), *other_control),
            Err(Error::Busy)
        );
        (next, last.spent)
    });
    if index == 0 {
        assert_eq!(enter(), Err(FundError::Execution(Error::Budget)));
        let (submit, branch) = units
            .issue_permit(unit, UnitRights::SUBMIT, &NO_STOP, Slow)
            .unwrap();
        assert_eq!(stop(fund, proof(first), submit), Err(Error::Denied));
        submit.release().unwrap();
        NO_STOP.reclaim(branch.branch_id(), Slow).unwrap();
    }
    while clock.sample().unwrap().count() <= shuts {
        spin_loop();
    }
    let closed = handoff::advance_funded_period(room, dispatchers, fund, period).unwrap();
    let spent = denied.map_or(paid.spent, |(_, spent)| spent);
    assert_eq!(closed.spent, spent);
    assert!(room.funded_period(dispatchers, fund).is_err());
    if index == 1 {
        // The accepted wait becomes Ready only when Sign actually settles
        // it after final close. The Capacity continuation is already Ready.
        assert_eq!(stop(fund, proof(first), control), Err(Error::Busy));
        drain(local, fund);
    }
    assert_eq!(stop(old, proof(first), control), Err(Error::Gone));
    assert_eq!(
        stop(fund, proof(LOCALS[1 - index].first()), control),
        Err(Error::Gone)
    );
    assert_eq!(stop(fund, proof(local.first()), control), Err(Error::Gone));
    assert_eq!(
        handoff::stop_with_permit(units, room, control, Slow),
        Err(Error::Busy)
    );
    let wrong_kind = if index == 0 {
        unsafe { FundedStackRelease::deadline(first) }
    } else {
        unsafe { FundedStackRelease::interrupted(first) }
    };
    assert_eq!(stop(fund, wrong_kind, control), Err(Error::Busy));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Live));
    assert!(matches!(
        handoff::detach_fund(room, dispatchers, fund, local.sign()),
        Err(FundError::Execution(Error::Busy))
    ));
    assert_eq!(stop(fund, proof(first), control), Ok(Stop::Selected));
    handoff::finish_end(units, room, unit).unwrap();
    control.release().unwrap();
    assert_eq!(units.reap(unit), Ok(End::Cancelled));
    CONTROL[index].reclaim(role.branch_id(), Slow).unwrap();
    if let Some((other, other_control, role)) = contender {
        let next = denied.unwrap().0;
        assert_eq!(stop(fund, proof(next), other_control), Ok(Stop::Selected));
        handoff::finish_end(units, room, other).unwrap();
        other_control.release().unwrap();
        assert_eq!(units.reap(other), Ok(End::Cancelled));
        CONTROL[2].reclaim(role.branch_id(), Slow).unwrap();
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
    let unit = unsafe { handoff::create_funded(units, room, fund, |_| RETURNED, span) }.unwrap();
    assert_ne!(unit, original.unit());
    let (control, role) = units
        .issue_permit(unit, UnitRights::STOP, &CONTROL[index], Slow)
        .unwrap();
    handoff::submit(units, room, unit).unwrap();
    for id in [old, fund] {
        assert_eq!(
            handoff::stop_funded_ready_with_permit(
                units,
                room,
                dispatchers,
                id,
                FundedStackRelease::unentered(original),
                control,
                Slow
            ),
            Err(Error::Gone)
        );
    }
    handoff::begin_fund_detach(room, fund).unwrap();
    let next = handoff::enter_funded(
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
    handoff::finish_end(units, room, unit).unwrap();
    control.release().unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: RETURNED }));
    CONTROL[index].reclaim(role.branch_id(), Slow).unwrap();
    // This short entry returned while its original stop comparison was still
    // armed. The owner must settle that effect before releasing the timer.
    drain(local, fund);
    let detached = handoff::detach_fund(room, dispatchers, fund, local.sign()).unwrap();
    assert_eq!(detached.periods[0].settlement().unwrap().spent, paid.spent);
}

fn drain(local: &'static Local, fund: FundId) {
    let execution = execution();
    let (room, dispatchers) = (&execution.room, &execution.dispatchers);
    loop {
        match handoff::service_funded_deadlines(
            room,
            dispatchers,
            fund,
            local.sign(),
            NonZeroUsize::MIN,
        ) {
            Ok(DeadlineProgress::Idle) => break,
            Ok(DeadlineProgress::Recheck)
            | Err(FundError::Timer(StopFailure::Riscv(Failure::Busy))) => continue,
            Ok(DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt) => receive_idle(local),
            Err(error) => panic!("final Sign service: {error:?}"),
        }
    }
}
