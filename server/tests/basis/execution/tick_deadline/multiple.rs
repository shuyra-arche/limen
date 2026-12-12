//! A finite Tick, Copy, Unit and Pend wait on the exact native clock and comparator.

use core::{num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use guest::execution::UnitHome;
use limen_server::basis::copy::Queue;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use {
    limen_server::{
        basis::{
            copy::{CloseProgress, CopyWaits, Limits, Permit, QueueId, Rights},
            pend::{self, HoldingAccess, HoldingSlot, RootSupply, ShutPermit},
            room::Occupancy,
            sign::{Tick, WaitOutcome, WaitResult},
            unit::{End, UnitId, UnitPermit, UnitRights},
        },
        cross::park::{self as execution, DeadlineError, DeadlineProgress, WaitSet, WaitSource},
        utils::sync::treaty::{TurnLock, TurnMode::Slow},
    },
    metal::{boot::treaty::write, chrono::treaty::Clock, interrupt::treaty::Reminder},
};

use super::LocalSign;

static SET: WaitSet<1, 4> = WaitSet::new();
static TICK: Tick<1> = Tick::new();
use limen_server::basis::{cage::ObjectSlot, copy::QueueOwner};
static HOME: limen_server::basis::cage::CageStorage = limen_server::basis::cage::CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<1>> = ObjectSlot::new();
static QUEUE: Queue<1> = Queue::new();
static WAITS: CopyWaits<1> = CopyWaits::new();
static ROOT: HoldingSlot<Permit> = HoldingSlot::new();
static INSPECT: HoldingSlot<UnitPermit> = HoldingSlot::new();
static WATCH: HoldingSlot<ShutPermit> = HoldingSlot::new();
static INPUT: TurnLock<Option<Input>> = TurnLock::new(None);

#[derive(Clone, Copy)]
struct Input {
    id: QueueId,
    pull: HoldingAccess<Permit>,
    subject: UnitId,
    inspect: HoldingAccess<UnitPermit>,
    watch: HoldingAccess<ShutPermit>,
}

const DELAY: Duration = Duration::from_millis(700);

fn observe(current: &Current, clock: &Clock) -> WaitResult {
    let Input {
        id,
        pull,
        subject,
        inspect,
        watch,
    } = INPUT.acquire(|input| input.unwrap()).unwrap();
    let (_, sign) = super::super::tick_sources();
    let deadline = clock.sample().unwrap().after(DELAY).unwrap();
    let sources = [
        WaitSource::Pend {
            permit: watch.into(),
        },
        WaitSource::Tick(&TICK),
        WaitSource::Copy {
            queue: &QUEUE,
            id,
            waits: &WAITS,
            permit: pull.into(),
        },
        WaitSource::Unit {
            unit: subject,
            permit: inspect.into(),
        },
    ];
    unsafe { current.wait_any_until(&SET, &sources, sign, deadline) }.unwrap()
}

fn due(current: &mut Current) -> u64 {
    let (clock, _) = super::super::tick_sources();
    let start = clock.sample().unwrap();
    assert_eq!(
        observe(current, clock),
        WaitResult {
            outcome: WaitOutcome::TimedOut,
            source: None
        }
    );
    assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= DELAY);
    50
}

fn event(current: &mut Current) -> u64 {
    let (clock, _) = super::super::tick_sources();
    assert_eq!(
        observe(current, clock),
        WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(0)
        }
    );
    51
}

pub(in super::super) fn service<T: Reminder>(
    runtime: &Resident,
    sign: &'static LocalSign,
    timer: &mut T,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    // The native fixture retains the exclusive comparator and its receiver.
    unsafe {
        execution::service_wait_deadlines(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &SET,
            sign,
            timer,
            NonZeroUsize::new(4).unwrap(),
        )
    }
}

pub(super) fn check<T>(
    runtime: &'static Resident,
    clock: &Clock,
    timer: &mut T,
    mut service: impl FnMut(&mut T) -> DeadlineProgress,
    mut receive: impl FnMut(&mut T),
) {
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let enter = || occupancy_entry::enter(units, room, dispatchers, runtime.terminal).unwrap();
    let vacate = |occupancy| occupancy_leave::vacate(units, room, dispatchers, occupancy).unwrap();
    let finish = |original: Occupancy, value| {
        let returned = enter().unwrap();
        assert_eq!(returned.unit(), original.unit());
        assert_eq!(returned.admission(), original.admission());
        assert_ne!(returned, original);
        vacate(returned);
        ending::finish_end(units, room, returned.unit()).unwrap();
        assert_eq!(units.reap(returned.unit()), Ok(End::Returned { value }));
    };

    let owner = QUEUE
        .create(Limits {
            message_bytes: 1,
            queued_bytes: 1,
        })
        .unwrap();
    let home = HOME.create().unwrap();
    let (owner, grant, _) = owner
        .publish_in(
            home.directory(),
            &OBJECT,
            Rights::PULL.union(Rights::DELETE),
            RootSupply::new(super::super::copy_material::supply(), &ROOT),
            Slow,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let id = owner.id();
    let subject = unsafe {
        limen_server::cross::founding::create(units, |_| panic!("dormant source entered"))
    }
    .unwrap();
    static UNIT_HOME: UnitHome = UnitHome::new();
    let (_home, subject_object) = UNIT_HOME.publish(units, subject);
    let records = super::super::wait_material::unit::supply();
    let (inspect, revoke) = subject_object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(records, &INSPECT),
            Slow,
        )
        .unwrap();
    let (watch, _) = revoke
        .issue_shut_observer(
            RootSupply::new(super::super::wait_material::shut::supply(), &WATCH),
            Slow,
        )
        .unwrap();
    INPUT
        .acquire(|input| {
            *input = Some(Input {
                id,
                pull: grant,
                subject,
                inspect,
                watch,
            })
        })
        .unwrap();

    let unit = unsafe { limen_server::cross::founding::create(units, due) }.unwrap();
    admission::submit(units, room, unit).unwrap();
    let original = enter().unwrap();
    vacate(original);
    assert_eq!(enter(), None);
    assert_eq!(service(timer), DeadlineProgress::Armed);
    let start = clock.sample().unwrap();
    let drain = |timer: &mut T,
                 service: &mut dyn FnMut(&mut T) -> DeadlineProgress,
                 receive: &mut dyn FnMut(&mut T),
                 start| {
        loop {
            match service(timer) {
                DeadlineProgress::Idle => break,
                DeadlineProgress::Recheck => {}
                DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => receive(timer),
            }
            assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(5));
        }
    };
    receive(timer);
    drain(timer, &mut service, &mut receive, start);
    finish(original, 50);

    let unit = unsafe { limen_server::cross::founding::create(units, event) }.unwrap();
    admission::submit(units, room, unit).unwrap();
    let original = enter().unwrap();
    assert_eq!(service(timer), DeadlineProgress::Armed);
    let record = super::super::wait_material::unit_roots::discover(
        &subject_object,
        records,
        inspect.pend_id(),
    );
    inspect.release().unwrap();
    ending::stop_dormant(units, room, subject).unwrap();
    revoke.revoke().unwrap();
    assert_eq!(record.reclaim(Slow), Err(pend::Error::References));
    assert_eq!(service(timer), DeadlineProgress::Recheck);
    record.reclaim(Slow).unwrap();
    watch.release().unwrap();
    super::super::wait_material::shut::reclaim_root(subject_object.publication(), watch.pend_id());
    ending::finish_end(units, room, subject).unwrap();
    assert_eq!(subject_object.reap(units, Slow), Ok(End::Cancelled));
    QUEUE.delete(id, grant, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Retired));
    vacate(original);
    // Resume while the actual comparator still owns its original reception.
    assert_eq!(service(timer), DeadlineProgress::Armed);
    finish(original, 51);
    drain(timer, &mut service, &mut receive, clock.sample().unwrap());
    assert_eq!(enter(), None);
    grant.release().unwrap();
    super::super::copy_material::reclaim(owner.publication(), grant.pend_id(), Slow);
    write(
        "PASS sign-multiple-deadline native-irq=1 event-first=1 loser-cleanup=1 unit-source=1 pend-source=1\n",
    );
}
