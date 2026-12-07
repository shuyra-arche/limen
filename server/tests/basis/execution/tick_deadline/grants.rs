//! Finite LISTEN observations use the original comparator and retain the branch through settlement.
use core::{
    mem::MaybeUninit,
    num::NonZeroUsize,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    self,
    basis::{
        cage::{CageStorage, ObjectProgress, ObjectSlot},
        pend::{self, HoldingAccess, HoldingSlot, RootSupply},
        sign::{SignPermit, SignRights, Tick, TickGrants, TickOwner, TickPublication, WaitOutcome},
        unit::End,
    },
    cross::park::{self as execution, DeadlineProgress, WaitSet, WaitSource},
    metal::sync::treaty::{TurnLock, TurnMode::Slow},
};

#[path = "../../sign/tick_grants/publication.rs"]
mod publication;
static HOME: CageStorage = CageStorage::new();
static SLOT: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
static SET: super::SingleWait = WaitSet::new();
static mut GRANTS: TickGrants<1> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<1>> = MaybeUninit::uninit();
static ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();
static DEADLINE: AtomicU64 = AtomicU64::new(0);
static INPUT: TurnLock<Option<(HoldingAccess<SignPermit>, Case)>> = TurnLock::new(None);

#[derive(Clone, Copy, Eq, PartialEq)]
enum Case {
    Withdraw,
    Revoked,
    Due,
}

fn tick() -> &'static Tick<1> {
    unsafe { (&*(&raw const TICK)).assume_init_ref() }
}

fn listener(current: &mut Current) -> u64 {
    let (grant, case) = INPUT.acquire(Option::take).unwrap().unwrap();
    let (clock, sign) = super::super::tick_sources();
    let now = clock.sample().unwrap().count();
    let delay = if case == Case::Due { 1 } else { 60 };
    let target = now.checked_add(delay * clock.frequency().get()).unwrap();
    DEADLINE.store(target, Relaxed);
    let result = unsafe {
        current.wait_any_until(
            &SET,
            &[WaitSource::Listen {
                tick: tick(),
                permit: grant.into(),
            }],
            sign,
            clock.deadline(target),
        )
    }
    .map(|result| result.outcome);
    if case == Case::Due {
        assert_eq!(result, Ok(WaitOutcome::TimedOut));
        assert!(clock.sample().unwrap().count() >= target);
    } else {
        assert_eq!(result, Ok(WaitOutcome::Cancelled));
        assert!(clock.sample().unwrap().count() < target);
    }
    19
}

pub(super) fn check<T>(
    runtime: &'static Resident,
    timer: &mut T,
    mut service: impl FnMut(&mut T, &super::SingleWait) -> DeadlineProgress,
    mut receive: impl FnMut(&mut T),
) {
    let records = super::super::wait_material::sign::supply();
    let supply = unsafe { Tick::with_grants(&mut *(&raw mut TICK), &mut *(&raw mut GRANTS)) };
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let (clock, _) = super::super::tick_sources();
    let enter = || occupancy_entry::enter(units, room, dispatchers, runtime.terminal).unwrap();

    let home = HOME.create().unwrap();
    for case in [Case::Withdraw, Case::Revoked, Case::Due] {
        let TickPublication {
            object,
            id,
            holding: source,
            revoker: role,
        } = supply
            .create_tick(
                home.directory(),
                &SLOT,
                SignRights::LISTEN,
                RootSupply::new(records, &ROOT),
                Slow,
            )
            .unwrap();
        INPUT
            .acquire(|input| *input = Some((source, case)))
            .unwrap();
        let unit = unsafe { limen_server::cross::founding::create(units, listener) }.unwrap();
        let admission = admission::submit(units, room, unit).unwrap();
        let original = enter().unwrap();
        assert_eq!(original.unit(), unit);
        if case == Case::Withdraw {
            execution::withdraw_wait(units, room, &SET, unit, admission).unwrap();
            assert_eq!(service(timer, &SET), DeadlineProgress::Recheck);
        }
        occupancy_leave::vacate(units, room, dispatchers, original).unwrap();
        if case == Case::Due {
            assert_eq!(service(timer, &SET), DeadlineProgress::Armed);
        }
        match case {
            Case::Withdraw => {}
            Case::Due => {
                role.revoke().unwrap();
            }
            Case::Revoked => {
                object.revoke(Slow).unwrap();
                // The original Cage discovers the finite LISTEN use. Its
                // comparator and Tock still own the accepted registration.
                assert!(matches!(
                    object.advance(Slow).unwrap(),
                    ObjectProgress::AwaitUse(_)
                ));
                assert!(SLOT.returned().unwrap().is_none());
            }
        }
        let record = publication::root(&object, records, role.pend_id());
        source.release().unwrap();
        assert_eq!(record.reclaim(Slow), Err(pend::Error::References));
        // Plain service cannot take over the finite clock's registration.
        assert_eq!(
            execution::service_waits(units, room, dispatchers, &SET, NonZeroUsize::MIN)
                .unwrap()
                .settled,
            0
        );
        assert_eq!(enter(), None);
        if case == Case::Due {
            // Revocation has happened, but no service has selected it. The
            // comparator may first interrupt early. Service the clock only once
            // its original trusted sample actually qualifies the timeout.
            receive(timer);
            while clock.sample().unwrap().count() < DEADLINE.load(Relaxed) {
                core::hint::spin_loop();
            }
        }
        let start = clock.sample().unwrap();
        loop {
            match service(timer, &SET) {
                DeadlineProgress::Idle => break,
                DeadlineProgress::Recheck => {}
                DeadlineProgress::Armed | DeadlineProgress::AwaitInterrupt => receive(timer),
            }
            assert!(clock.sample().unwrap().elapsed_since(start).unwrap() < Duration::from_secs(4));
        }
        record.reclaim(Slow).unwrap();
        tick().collect_grants(id, 1).unwrap();
        let returned = publication::detach(&object, &SLOT);
        returned.take().unwrap().retire().unwrap();
        returned.retire(Slow).unwrap();
        if case == Case::Withdraw {
            assert_eq!(enter(), None);
            assert_ne!(admission::submit(units, room, unit).unwrap(), admission);
        }
        let returned = enter().unwrap();
        assert_eq!(returned.unit(), unit);
        occupancy_leave::vacate(units, room, dispatchers, returned).unwrap();
        ending::finish_end(units, room, unit).unwrap();
        assert_eq!(units.reap(unit), Ok(End::Returned { value: 19 }));
    }
}
