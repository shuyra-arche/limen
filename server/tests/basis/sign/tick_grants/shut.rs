//! Real Pend closure and independent observation authority on the shared Tock.

use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::{
    basis::{
        pend::{
            self, HoldingAccess, HoldingSlot, RecordCursor, RecordDiscovery, RootSupply,
            ShutPermit, Sweep, SweepProgress,
        },
        sign::{Tick, WaitOutcome, WaitResult},
        unit::{End, PublishedUnit, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        execution::Error,
        park::{self as execution, WaitProgress, WaitSet, WaitSource},
    },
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
    let unit = unsafe { limen_server::cross::founding::create(&runtime.units, entry) }.unwrap();
    admission::submit(&runtime.units, &runtime.room, unit).unwrap();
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
    let records = super::wait_material::unit::supply();
    static PARENT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static TARGET: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static ORIGINAL: HoldingSlot<ShutPermit> = HoldingSlot::new();
    static REPLACEMENT: HoldingSlot<ShutPermit> = HoldingSlot::new();

    let (parent, revoker) = object
        .issue_permit(
            &runtime.units,
            UnitRights::STOP,
            RootSupply::new(records, &PARENT),
            Slow,
        )
        .unwrap();
    let (target, target_revoker) = runtime
        .units
        .derive_permit(parent, records, &TARGET, UnitRights::STOP, Slow)
        .unwrap();
    let record = super::unit_derived::discover(records, target.pend_id());
    let (original, _) = target_revoker
        .issue_shut_observer(
            RootSupply::new(super::wait_material::shut::supply(), &ORIGINAL),
            Slow,
        )
        .unwrap();

    give(original);
    let listener = submit(runtime, wait);
    let original_leave = dispatch(runtime, listener);
    let sweep = revoker.revoke().unwrap();

    // The parent denies new target operations now. The child's own Shut
    // has yet to be committed by the branch handoff.
    assert_eq!(service(runtime, &SINGLE), QUIET);
    assert!(record.resume_revocation().unwrap().is_none());
    assert_eq!(sweep.advance(Slow), Ok(SweepProgress::Pending));
    assert!(record.resume_revocation().unwrap().is_some());
    target.release().unwrap();
    finish_sweep(&sweep);
    assert_eq!(record.reclaim(Slow), Err(pend::Error::References));

    // Finish the source duty while the waiter still owes its actual Vacate.
    assert_eq!(service(runtime, &SINGLE), AWAIT_LEAVE);
    record.reclaim(Slow).unwrap();
    let (replacement, replacement_revoker) = object
        .issue_permit(
            &runtime.units,
            UnitRights::STOP,
            RootSupply::new(records, &TARGET),
            Slow,
        )
        .unwrap();
    assert_ne!(replacement.pend_id(), target.pend_id());
    let (fresh, _) = replacement_revoker
        .issue_shut_observer(
            RootSupply::new(super::wait_material::shut::supply(), &REPLACEMENT),
            Slow,
        )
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
    super::wait_material::shut::reclaim_root(object.publication(), original.pend_id());
    super::wait_material::shut::reclaim_root(object.publication(), fresh.pend_id());
    replacement.release().unwrap();
    super::wait_material::unit_roots::discover(object, records, replacement.pend_id())
        .reclaim(Slow)
        .unwrap();
    parent.release().unwrap();
    super::wait_material::unit_roots::discover(object, records, parent.pend_id())
        .reclaim(Slow)
        .unwrap();
}

fn observer_revocation(runtime: &'static Resident, object: &PublishedUnit) {
    let records = super::wait_material::unit::supply();
    static TARGET: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static ROOT: HoldingSlot<ShutPermit> = HoldingSlot::new();
    static CHILD: HoldingSlot<ShutPermit> = HoldingSlot::new();

    let (target, target_revoker) = object
        .issue_permit(
            &runtime.units,
            UnitRights::STOP,
            RootSupply::new(records, &TARGET),
            Slow,
        )
        .unwrap();
    let record = super::wait_material::unit_roots::discover(object, records, target.pend_id());
    let (root, revoke) = target_revoker
        .issue_shut_observer(
            RootSupply::new(super::wait_material::shut::supply(), &ROOT),
            Slow,
        )
        .unwrap();
    let (watch, _) = root
        .derive_shut_observer(super::wait_material::shut::supply(), &CHILD, Slow)
        .unwrap();
    give(watch);
    let listener = submit(runtime, wait);
    let original_leave = dispatch(runtime, listener);

    let observer_sweep = revoke.revoke().unwrap();
    assert!(record.resume_revocation().unwrap().is_none());
    assert_eq!(observer_sweep.advance(Slow), Ok(SweepProgress::Pending));
    assert_eq!(observer_sweep.advance(Slow), Ok(SweepProgress::AwaitUse));
    assert_eq!(service(runtime, &SINGLE), AWAIT_LEAVE);
    assert!(record.resume_revocation().unwrap().is_none());
    target_revoker.revoke().unwrap();
    watch.release().unwrap();
    root.release().unwrap();
    finish_sweep(&observer_sweep);
    let RecordDiscovery::Found(child) = super::wait_material::shut::supply()
        .discover_child(&mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("the original derived observer remains discoverable");
    };
    assert_eq!(child.pend_id(), watch.pend_id());
    child.reclaim(Slow).unwrap();
    super::wait_material::shut::reclaim_root(object.publication(), root.pend_id());

    vacate(runtime, original_leave);
    assert_eq!(service(runtime, &SINGLE), SETTLED);
    finish(runtime, listener, 41);
    target.release().unwrap();
    record.reclaim(Slow).unwrap();
}

fn losing_branch(runtime: &'static Resident, object: &PublishedUnit) {
    let records = super::wait_material::unit::supply();
    static TARGET: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static WATCH: HoldingSlot<ShutPermit> = HoldingSlot::new();
    let (target, revoke) = object
        .issue_permit(
            &runtime.units,
            UnitRights::STOP,
            RootSupply::new(records, &TARGET),
            Slow,
        )
        .unwrap();
    let record = super::wait_material::unit_roots::discover(object, records, target.pend_id());
    let (permit, _) = revoke
        .issue_shut_observer(
            RootSupply::new(super::wait_material::shut::supply(), &WATCH),
            Slow,
        )
        .unwrap();
    give(permit);
    let listener = submit(runtime, wait_tick);
    let original_leave = dispatch(runtime, listener);

    TICK.raise().unwrap();
    assert_eq!(service(runtime, &MIXED), QUIET);
    assert_eq!(service(runtime, &MIXED), AWAIT_LEAVE);
    let sweep = revoke.revoke().unwrap();
    finish_sweep(&sweep);
    target.release().unwrap();
    assert_eq!(record.reclaim(Slow), Err(pend::Error::References));
    assert_eq!(service(runtime, &MIXED), AWAIT_LEAVE);
    record.reclaim(Slow).unwrap();

    vacate(runtime, original_leave);
    assert_eq!(service(runtime, &MIXED), SETTLED);
    finish(runtime, listener, 43);
    permit.release().unwrap();
    super::wait_material::shut::reclaim_root(object.publication(), permit.pend_id());
}

pub(super) fn check(runtime: &'static Resident) {
    let subject = unsafe {
        limen_server::cross::founding::create(&runtime.units, |_| {
            panic!("authority subject dispatched")
        })
    }
    .unwrap();
    static HOME: guest::execution::UnitHome = guest::execution::UnitHome::new();
    let (_home, object) = HOME.publish(&runtime.units, subject);
    inherited_close(runtime, &object);
    observer_revocation(runtime, &object);
    losing_branch(runtime, &object);
    ending::stop_dormant(&runtime.units, &runtime.room, subject).unwrap();
    ending::finish_end(&runtime.units, &runtime.room, subject).unwrap();
    assert_eq!(object.reap(&runtime.units, Slow), Ok(End::Cancelled));
    write("PASS sign-pend inherited=1 independent=1 immediate=1 loser=1 reuse=1\n");
}
