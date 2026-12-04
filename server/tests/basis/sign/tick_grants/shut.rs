//! Real Pend closure and independent observation authority on the shared Tock.

use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::{
    basis::{
        pend::{self, DirectSlot, HoldingAccess, ShutPermit, Sweep, SweepProgress},
        sign::{Tick, WaitOutcome, WaitResult},
        unit::{End, PublishedUnit, UnitId, UnitPermit, UnitRights},
    },
    cross::execution::{self, Current, Error, WaitProgress, WaitSet, WaitSource},
    metal::{
        platform::boot::treaty::write,
        sync::treaty::{TurnLock, TurnMode::Slow},
    },
};

use super::{dispatch, finish, vacate};

type Single = WaitSet<1, 1>;
static SINGLE: Single = WaitSet::new();
static MIXED: WaitSet<1, 2> = WaitSet::new();
static TICK: Tick<1> = Tick::new();
static INPUT: TurnLock<Option<HoldingAccess<ShutPermit>>> = TurnLock::new(None);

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

fn give(permit: HoldingAccess<ShutPermit>) {
    INPUT.acquire(|input| *input = Some(permit)).unwrap();
}

fn source() -> WaitSource<'static> {
    let permit = INPUT.acquire(|input| input.unwrap()).unwrap();
    WaitSource::Pend {
        permit: permit.into(),
    }
}

fn event(index: u8) -> Result<WaitResult, Error> {
    Ok(WaitResult {
        outcome: WaitOutcome::Event,
        source: Some(index),
    })
}

fn wait(current: &mut Current) -> u64 {
    match unsafe { current.wait_any(&SINGLE, &[source()]) } {
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(0),
        }) => 40,
        Ok(WaitResult {
            outcome: WaitOutcome::Cancelled,
            source: Some(0),
        }) => 41,
        Err(Error::Gone) => 42,
        result => panic!("unexpected Pend observation {result:?}"),
    }
}

fn wait_tick(current: &mut Current) -> u64 {
    assert_eq!(
        unsafe { current.wait_any(&MIXED, &[source(), WaitSource::Tick(&TICK)]) },
        event(1)
    );
    43
}

fn service<const M: usize>(runtime: &'static Resident, set: &WaitSet<1, M>) -> WaitProgress {
    execution::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        set,
        NonZeroUsize::MIN,
    )
    .unwrap()
}

fn submit(runtime: &'static Resident, entry: fn(&mut Current) -> u64) -> UnitId {
    let unit = unsafe { execution::create(&runtime.units, entry) }.unwrap();
    execution::submit(&runtime.units, &runtime.room, unit).unwrap();
    unit
}

fn finish_sweep(sweep: &Sweep) {
    for _ in 0..12 {
        match sweep.advance(Slow).unwrap() {
            SweepProgress::Settled => return,
            SweepProgress::Pending => {}
            SweepProgress::AwaitUse => panic!("the branch still has a resource use"),
        }
    }
    panic!("branch sweep remained pending");
}

fn inherited_close(runtime: &'static Resident, object: &PublishedUnit) {
    static PARENT: DirectSlot<UnitPermit> = DirectSlot::new();
    static TARGET: DirectSlot<UnitPermit> = DirectSlot::new();
    static ORIGINAL: DirectSlot<ShutPermit> = DirectSlot::new();
    static REPLACEMENT: DirectSlot<ShutPermit> = DirectSlot::new();

    let (parent, revoker) = object
        .issue_permit(&runtime.units, UnitRights::STOP, &PARENT, Slow)
        .unwrap();
    let (target, target_revoker) = runtime
        .units
        .derive_permit(parent, &TARGET, UnitRights::STOP, Slow)
        .unwrap();
    let (original, _) = target_revoker.issue_shut_observer(&ORIGINAL, Slow).unwrap();

    give(original);
    let listener = submit(runtime, wait);
    let original_leave = dispatch(runtime, listener);
    let sweep = revoker.revoke().unwrap();

    // The parent denies new target operations now. The child's own Shut
    // has yet to be committed by the branch handoff.
    assert_eq!(service(runtime, &SINGLE), QUIET);
    assert!(TARGET.resume_revocation().unwrap().is_none());
    assert_eq!(sweep.advance(Slow), Ok(SweepProgress::Pending));
    assert!(TARGET.resume_revocation().unwrap().is_some());
    target.release().unwrap();
    finish_sweep(&sweep);
    assert_eq!(
        TARGET.reclaim(target.pend_id(), Slow),
        Err(pend::Error::References)
    );

    // Finish the source duty while the waiter still owes its actual Vacate.
    assert_eq!(service(runtime, &SINGLE), AWAIT_LEAVE);
    TARGET.reclaim(target.pend_id(), Slow).unwrap();
    let (replacement, replacement_revoker) = object
        .issue_permit(&runtime.units, UnitRights::STOP, &TARGET, Slow)
        .unwrap();
    assert_ne!(replacement.pend_id(), target.pend_id());
    let (fresh, _) = replacement_revoker
        .issue_shut_observer(&REPLACEMENT, Slow)
        .unwrap();
    replacement_revoker.revoke().unwrap();

    vacate(runtime, original_leave);
    assert_eq!(service(runtime, &SINGLE), SETTLED);
    finish(runtime, listener, 40);

    give(original);
    let stale = submit(runtime, wait);
    finish(runtime, stale, 42);
    assert_eq!(service(runtime, &SINGLE), QUIET);

    give(fresh);
    let immediate = submit(runtime, wait);
    finish(runtime, immediate, 40);
    assert_eq!(service(runtime, &SINGLE), QUIET);

    original.release().unwrap();
    fresh.release().unwrap();
    replacement.release().unwrap();
    TARGET.reclaim(replacement.pend_id(), Slow).unwrap();
    parent.release().unwrap();
    PARENT.reclaim(parent.pend_id(), Slow).unwrap();
}

fn observer_revocation(runtime: &'static Resident, object: &PublishedUnit) {
    static TARGET: DirectSlot<UnitPermit> = DirectSlot::new();
    static ROOT: DirectSlot<ShutPermit> = DirectSlot::new();
    static CHILD: DirectSlot<ShutPermit> = DirectSlot::new();

    let (target, target_revoker) = object
        .issue_permit(&runtime.units, UnitRights::STOP, &TARGET, Slow)
        .unwrap();
    let (root, revoke) = target_revoker.issue_shut_observer(&ROOT, Slow).unwrap();
    let (watch, _) = root.derive_shut_observer(&CHILD, Slow).unwrap();
    give(watch);
    let listener = submit(runtime, wait);
    let original_leave = dispatch(runtime, listener);

    let observer_sweep = revoke.revoke().unwrap();
    assert!(TARGET.resume_revocation().unwrap().is_none());
    assert_eq!(observer_sweep.advance(Slow), Ok(SweepProgress::Pending));
    assert_eq!(observer_sweep.advance(Slow), Ok(SweepProgress::AwaitUse));
    assert_eq!(service(runtime, &SINGLE), AWAIT_LEAVE);
    assert!(TARGET.resume_revocation().unwrap().is_none());
    target_revoker.revoke().unwrap();
    watch.release().unwrap();
    root.release().unwrap();
    finish_sweep(&observer_sweep);
    CHILD.reclaim(watch.pend_id(), Slow).unwrap();
    ROOT.reclaim(root.pend_id(), Slow).unwrap();

    vacate(runtime, original_leave);
    assert_eq!(service(runtime, &SINGLE), SETTLED);
    finish(runtime, listener, 41);
    target.release().unwrap();
    TARGET.reclaim(target.pend_id(), Slow).unwrap();
}

fn losing_branch(runtime: &'static Resident, object: &PublishedUnit) {
    static TARGET: DirectSlot<UnitPermit> = DirectSlot::new();
    static WATCH: DirectSlot<ShutPermit> = DirectSlot::new();
    let (target, revoke) = object
        .issue_permit(&runtime.units, UnitRights::STOP, &TARGET, Slow)
        .unwrap();
    let (permit, _) = revoke.issue_shut_observer(&WATCH, Slow).unwrap();
    give(permit);
    let listener = submit(runtime, wait_tick);
    let original_leave = dispatch(runtime, listener);

    TICK.raise().unwrap();
    assert_eq!(service(runtime, &MIXED), QUIET);
    assert_eq!(service(runtime, &MIXED), AWAIT_LEAVE);
    let sweep = revoke.revoke().unwrap();
    finish_sweep(&sweep);
    target.release().unwrap();
    assert_eq!(
        TARGET.reclaim(target.pend_id(), Slow),
        Err(pend::Error::References)
    );
    assert_eq!(service(runtime, &MIXED), AWAIT_LEAVE);
    TARGET.reclaim(target.pend_id(), Slow).unwrap();

    vacate(runtime, original_leave);
    assert_eq!(service(runtime, &MIXED), SETTLED);
    finish(runtime, listener, 43);
    permit.release().unwrap();
}

pub(super) fn check(runtime: &'static Resident) {
    let subject =
        unsafe { execution::create(&runtime.units, |_| panic!("authority subject dispatched")) }
            .unwrap();
    static HOME: guest::execution::UnitHome = guest::execution::UnitHome::new();
    let (_home, object) = HOME.publish(&runtime.units, subject);
    inherited_close(runtime, &object);
    observer_revocation(runtime, &object);
    losing_branch(runtime, &object);
    execution::stop_dormant(&runtime.units, &runtime.room, subject).unwrap();
    execution::finish_end(&runtime.units, &runtime.room, subject).unwrap();
    assert_eq!(object.reap(&runtime.units, Slow), Ok(End::Cancelled));
    write("PASS sign-pend inherited=1 independent=1 immediate=1 loser=1 reuse=1\n");
}
