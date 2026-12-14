//! Two parked listeners and a separately authorized producer on a real dispatcher.

use core::{mem::MaybeUninit, num::NonZeroUsize};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use limen_server::cross::participation::establishment;
use {
    limen_server::{
        self,
        basis::{
            cage::{CageOwner, CageStorage, CloseProgress, LocalHandle, ObjectSlot},
            pend::{self, HoldingAccess, HoldingSlot, RootSupply},
            room::{Admissions, Occupancy, Participants},
            sign::{
                GrantError, SignPermit, SignRights, Tick, TickError, TickGrants, TickOwner,
                TickPublication, WaitOutcome,
            },
            unit::{End, KernelProfile, Stacks, UnitId, UnitRecord},
        },
        cross::{
            holding::{CageSource, HoldingSource, tick::Error as SignError},
            park::{self as execution, Error, WaitSet, WaitSource},
        },
        entry::boot::Boot,
        utils::sync::treaty::{TurnLock, TurnMode::Slow},
    },
    metal::processor::treaty::{Dispatchers, RuntimeEntry, Stack},
};

mod cage;
mod capacity;
mod copy;
mod copy_push;
mod derived;
mod multiple;
mod publication;
mod shut;
mod stop;
#[path = "../../unit/derived.rs"]
mod unit_derived;
#[path = "../../execution/wait_material.rs"]
mod wait_material;
use wait_material::copy as copy_material;

static HOME: CageStorage = CageStorage::new();
static SLOT: ObjectSlot<TickOwner<2>> = ObjectSlot::new();
static NEXT_SLOT: ObjectSlot<TickOwner<2>> = ObjectSlot::new();
static SET: WaitSet<2, 1> = WaitSet::new();
static mut STACKS: Stacks<3> = Stacks::new();
static mut WAIT_STACKS: [Stack<{ 32 * 1024 }>; 3] = [const { Stack::new() }; 3];
static mut RECORDS: [UnitRecord<KernelBinding>; 3] = [const { UnitRecord::EMPTY }; 3];
static mut ADMISSIONS: Admissions<3> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RESIDENT: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut ENTRY: MaybeUninit<RuntimeEntry<&'static Resident>> = MaybeUninit::uninit();

#[cfg(target_os = "uefi")]
pub(crate) use wait_material::prepare_uefi;

pub fn check(mut boot: Boot<'_>) {
    wait_material::prepare(&boot);
    // Debug construction of the 32-source input exceeds the default stack.
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    let wait_stacks = unsafe { &mut *(&raw mut WAIT_STACKS) };
    for (index, stack) in wait_stacks.iter_mut().enumerate() {
        assert!(stacks.supply(index, stack).is_ok());
    }
    let (units, room, dispatchers) = establishment::establish_with_stacks(
        boot.take_major().unwrap(),
        KernelProfile::Direct,
        stacks,
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    // Installed once before the three Units or their dispatcher can enter.
    let runtime = unsafe {
        (&mut *(&raw mut RESIDENT)).write(Resident {
            units,
            room,
            dispatchers,
            terminal: boot.terminal(),
        })
    };
    let entry = unsafe { (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(run, runtime)) };
    unsafe { runtime.dispatchers.run(entry) }.unwrap()
}

fn dispatch(runtime: &'static Resident, unit: UnitId) -> Occupancy {
    let occupancy = occupancy_entry::enter(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        runtime.terminal,
    )
    .unwrap()
    .expect("ready Unit");
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(runtime.dispatchers.pending_leave(), Ok(Some(occupancy)));
    occupancy
}

fn vacate(runtime: &'static Resident, occupancy: Occupancy) {
    occupancy_leave::vacate(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        occupancy,
    )
    .unwrap();
    assert_eq!(runtime.dispatchers.pending_leave(), Ok(None));
}

fn finish(runtime: &'static Resident, unit: UnitId, value: u64) {
    let occupancy = dispatch(runtime, unit);
    vacate(runtime, occupancy);
    ending::finish_end(&runtime.units, &runtime.room, unit).unwrap();
    assert_eq!(runtime.units.reap(unit), Ok(End::Returned { value }));
}

fn service<const N: usize>(runtime: &'static Resident, set: &WaitSet<N, 1>) -> usize {
    execution::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        set,
        NonZeroUsize::new(N).unwrap(),
    )
    .unwrap()
    .settled
}

fn run(runtime: &'static &'static Resident) -> ! {
    participation::attach(&runtime.room, &runtime.dispatchers).unwrap();
    independent_listeners(runtime);
    stop::check(runtime);
    cage::check();
    capacity::check(
        wait_material::sign::supply(),
        wait_material::sign::records(),
    );
    copy::check(runtime);
    copy_push::check(runtime);
    multiple::check(runtime);
    shut::check(runtime);
    wait_material::finish();
    guest::finish()
}

static mut INDEX: TickGrants<6> = TickGrants::new();
static mut SOURCE: MaybeUninit<Tick<2>> = MaybeUninit::uninit();
static ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();
static ANCESTORS: [HoldingSlot<SignPermit>; 2] = [const { HoldingSlot::new() }; 2];
static LISTEN: [HoldingSlot<SignPermit>; 2] = [const { HoldingSlot::new() }; 2];
static RAISE: HoldingSlot<SignPermit> = HoldingSlot::new();
static NEXT_ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();
static LISTENER_SPACE: CageStorage = CageStorage::new();
static NEXT_PARENT: HoldingSlot<SignPermit> = HoldingSlot::new();
static NEXT_CHILD: HoldingSlot<SignPermit> = HoldingSlot::new();
static QUIET: TurnLock<Option<HoldingAccess<SignPermit>>> = TurnLock::new(None);
static PRODUCER_SPACE: CageStorage = CageStorage::new();
static INPUT: TurnLock<Option<Grants>> = TurnLock::new(None);

#[derive(Clone, Copy)]
struct Grants {
    listen: HoldingAccess<SignPermit>,
    listener: LocalHandle,
    producer: LocalHandle,
}

fn tick() -> &'static Tick<2> {
    // The original ordinary dispatcher publishes the Tick before any Unit.
    unsafe { (&*(&raw const SOURCE)).assume_init_ref() }
}

fn grants() -> Grants {
    INPUT.acquire(|input| input.unwrap()).unwrap()
}

fn listen<'a>(
    current: &Current,
    permit: impl Into<HoldingSource<'a, SignPermit>>,
    expected: WaitOutcome,
) {
    let first = current.occupancy().unwrap();
    assert_eq!(
        unsafe {
            current.wait_any(
                &SET,
                &[WaitSource::Listen {
                    tick: tick(),
                    permit: permit.into(),
                }],
            )
        }
        .map(|result| result.outcome),
        Ok(expected)
    );
    let resumed = current.occupancy().unwrap();
    assert_ne!(resumed, first);
    assert_eq!(resumed.admission(), first.admission());
}

fn cancelled(current: &mut Current) -> u64 {
    let permit = (current.cage_source().unwrap().unwrap(), grants().listener);
    listen(current, permit, WaitOutcome::Cancelled);
    let before = current.occupancy().unwrap();
    assert!(
        unsafe {
            current.wait_any(
                &SET,
                &[WaitSource::Listen {
                    tick: tick(),
                    permit: permit.into(),
                }],
            )
        }
        .map(|result| result.outcome)
        .is_err()
    );
    assert_eq!(current.occupancy(), Ok(before));
    1
}

fn notified(current: &mut Current) -> u64 {
    listen(current, grants().listen, WaitOutcome::Event);
    2
}

fn producer(current: &mut Current) -> u64 {
    let source = (current.cage_source().unwrap().unwrap(), grants().producer);
    assert_eq!(
        tick().lower_with_permit(source, Slow),
        Err(SignError::Rights)
    );
    let before = current.occupancy().unwrap();
    assert_eq!(
        unsafe {
            current.wait_any(
                &SET,
                &[WaitSource::Listen {
                    tick: tick(),
                    permit: source.into(),
                }],
            )
        }
        .map(|result| result.outcome),
        Err(Error::Denied)
    );
    assert_eq!(current.occupancy(), Ok(before));
    tick().raise_with_permit(source, Slow).unwrap();
    tick().raise_with_permit(source, Slow).unwrap();
    3
}

fn final_listener(current: &mut Current) -> u64 {
    listen(current, grants().listen, WaitOutcome::SourceShut);
    4
}

fn park(runtime: &'static Resident, unit: UnitId) -> Occupancy {
    admission::submit(&runtime.units, &runtime.room, unit).unwrap();
    let left = dispatch(runtime, unit);
    vacate(runtime, left);
    left
}

fn empty(runtime: &'static Resident) {
    assert_eq!(
        occupancy_entry::enter(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            runtime.terminal
        ),
        Ok(None)
    );
}

fn independent_listeners(runtime: &'static Resident) {
    let records = wait_material::sign::supply();
    let supply = unsafe { Tick::with_grants(&mut *(&raw mut SOURCE), &mut *(&raw mut INDEX)) };
    let tick = supply.source();
    let home = HOME.create().unwrap();
    let TickPublication {
        object,
        id,
        holding: root,
        revoker: _,
    } = supply
        .create_tick(
            home.directory(),
            &SLOT,
            SignRights::ALL,
            RootSupply::new(records, &ROOT),
            Slow,
        )
        .unwrap();
    let (ancestor, revoke_first) = tick
        .derive_permit(root, records, &ANCESTORS[0], SignRights::LISTEN, Slow)
        .unwrap();
    let (parent, _) = tick
        .derive_permit(ancestor, records, &ANCESTORS[1], SignRights::LISTEN, Slow)
        .unwrap();
    let (first, _) = tick
        .derive_permit(parent, records, &LISTEN[0], SignRights::LISTEN, Slow)
        .unwrap();
    // The Caged listener will present the deepest accepted branch, even
    // after the intermediates return their own external holdings.
    assert!(matches!(
        tick.derive_permit(first, records, &LISTEN[1], SignRights::LISTEN, Slow),
        Err(SignError::Pend(pend::Error::Capacity))
    ));
    ancestor.release().unwrap();
    parent.release().unwrap();
    assert!(matches!(
        tick.derive_permit(first, records, &LISTEN[1], SignRights::RAISE, Slow),
        Err(SignError::Rights)
    ));
    let (second, _) = tick
        .derive_permit(root, records, &LISTEN[1], SignRights::LISTEN, Slow)
        .unwrap();
    let (sender_grant, _) = tick
        .derive_permit(root, records, &RAISE, SignRights::RAISE, Slow)
        .unwrap();
    assert_eq!(tick.raise_with_permit(second, Slow), Err(SignError::Rights));
    assert_eq!(tick.raise(), Err(TickError::Denied));
    assert_eq!(tick.lower(), Err(TickError::Denied));
    assert_eq!(tick.shut(), Err(TickError::Denied));

    let listener_cage = LISTENER_SPACE.create().unwrap();
    let listener_receive = listener_cage.reserve().unwrap();
    let listener_handle = tick
        .share_permit_to_cage(first, &listener_cage, listener_receive, Slow)
        .unwrap();
    let cage = PRODUCER_SPACE.create().unwrap();
    let receive = cage.reserve().unwrap();
    let producer_handle = tick
        .transfer_permit_to_cage(sender_grant, &cage, receive, Slow)
        .unwrap();
    assert!(tick.raise_with_permit(sender_grant, Slow).is_err());
    INPUT
        .acquire(|input| {
            *input = Some(Grants {
                listen: second,
                listener: listener_handle,
                producer: producer_handle,
            })
        })
        .unwrap();

    let cancelled = unsafe {
        limen_server::cross::founding::create_in_cage(
            &runtime.units,
            cancelled,
            listener_cage.reference(),
        )
    }
    .unwrap();
    let notified =
        unsafe { limen_server::cross::founding::create(&runtime.units, notified) }.unwrap();
    let sender = unsafe {
        limen_server::cross::founding::create_in_cage(&runtime.units, producer, cage.reference())
    }
    .unwrap();
    let old = park(runtime, cancelled);
    park(runtime, notified);
    assert_eq!(service(runtime, &SET), 0);
    empty(runtime);
    revoke_first.revoke().unwrap();
    // The producer raises before Sign has advanced either listener's Tock.
    admission::submit(&runtime.units, &runtime.room, sender).unwrap();
    finish(runtime, sender, 3);
    assert_eq!(service(runtime, &SET), 2);
    assert_eq!(service(runtime, &SET), 0);
    let mut seen = [false; 2];
    for _ in 0..2 {
        let resumed = occupancy_entry::enter(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            runtime.terminal,
        )
        .unwrap()
        .unwrap();
        let index = if resumed.unit() == cancelled {
            0
        } else {
            assert_eq!(resumed.unit(), notified);
            1
        };
        assert!(!seen[index]);
        seen[index] = true;
        vacate(runtime, resumed);
        ending::finish_end(&runtime.units, &runtime.room, resumed.unit()).unwrap();
        assert_eq!(
            runtime.units.reap(resumed.unit()),
            Ok(End::Returned {
                value: index as u64 + 1
            })
        );
    }
    assert_eq!(seen, [true, true]);
    empty(runtime);
    // The two Raise calls coalesced. Neither resolved wait consumed the level.
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(true));
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(false));
    CageSource::from_owner(&cage)
        .release(producer_handle, Slow)
        .unwrap();
    cage.receipts().forget(receive).unwrap();
    close(&cage);
    CageSource::from_owner(&listener_cage)
        .release(listener_handle, Slow)
        .unwrap();
    listener_cage.receipts().forget(listener_receive).unwrap();
    close(&listener_cage);

    // Releasing the last externally usable grant closes new operations.
    // This already accepted wait retains only its exact branch use.
    let last =
        unsafe { limen_server::cross::founding::create(&runtime.units, final_listener) }.unwrap();
    park(runtime, last);
    assert_eq!(
        execution::withdraw_wait(
            &runtime.units,
            &runtime.room,
            &SET,
            old.unit(),
            old.admission()
        ),
        Err(Error::Gone)
    );
    root.release().unwrap();
    second.release().unwrap();
    assert!(matches!(
        supply.create_tick(
            home.directory(),
            &NEXT_SLOT,
            SignRights::ALL,
            RootSupply::new(records, &NEXT_ROOT),
            Slow
        ),
        Err(GrantError::Tick(TickError::State))
    ));
    // Only the ordinary dispatcher advances this Tick after the final release.
    assert_eq!((0..8).map(|_| service(runtime, &SET)).sum::<usize>(), 1);
    finish(runtime, last, 4);
    empty(runtime);
    let returned = publication::detach(&object, &SLOT);
    let retired = returned.take().unwrap();
    retired.retire().unwrap();
    for holding in [second, sender_grant] {
        derived::discover(records, holding.pend_id())
            .reclaim(Slow)
            .unwrap();
    }

    // The first listener's revoked holding still exists. Its old target and
    // the retired generation's maintenance authority cannot act on the reuse.
    let TickPublication {
        object: next_object,
        id: next,
        holding: fresh,
        revoker: _,
    } = supply
        .create_tick(
            home.directory(),
            &NEXT_SLOT,
            SignRights::ALL,
            RootSupply::new(records, &NEXT_ROOT),
            Slow,
        )
        .unwrap();
    assert_ne!(next, id);
    assert_eq!(
        tick.collect_grants(id, 1),
        Err(GrantError::Tick(TickError::Gone))
    );
    assert_eq!(retired.retire(), Err(GrantError::Tick(TickError::Gone)));
    assert!(tick.raise_with_permit(first, Slow).is_err());
    assert_eq!(tick.lower_with_permit(fresh, Slow), Ok(false));
    quiet_revocation(runtime, fresh);
    tick.raise_with_permit(fresh, Slow).unwrap();
    assert_eq!(tick.lower_with_permit(fresh, Slow), Ok(true));
    first.release().unwrap();
    for holding in [first, parent, ancestor] {
        derived::discover(records, holding.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    publication::root(&object, records, root.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
    fresh.release().unwrap();
    for _ in 0..8 {
        tick.collect_grants(next, 1).unwrap();
    }
    let returned = publication::detach(&next_object, &NEXT_SLOT);
    returned.take().unwrap().retire().unwrap();
    publication::root(&next_object, records, fresh.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
    INPUT.acquire(|input| *input = None).unwrap();
}

fn close(cage: &CageOwner) {
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(Slow).unwrap() == CloseProgress::Retired));
}

fn quiet_listener(current: &mut Current) -> u64 {
    let permit = QUIET.acquire(|slot| slot.unwrap()).unwrap();
    listen(current, permit, WaitOutcome::Cancelled);
    5
}

fn quiet_survivor(current: &mut Current) -> u64 {
    listen(current, grants().listen, WaitOutcome::Event);
    6
}

fn quiet_revocation(runtime: &'static Resident, root: HoldingAccess<SignPermit>) {
    let records = wait_material::sign::supply();
    let tick = tick();
    let (parent, revoke) = tick
        .derive_permit(root, records, &NEXT_PARENT, SignRights::LISTEN, Slow)
        .unwrap();
    let (leaf, _) = tick
        .derive_permit(parent, records, &NEXT_CHILD, SignRights::LISTEN, Slow)
        .unwrap();
    QUIET.acquire(|slot| *slot = Some(leaf)).unwrap();
    INPUT
        .acquire(|slot| slot.as_mut().unwrap().listen = root)
        .unwrap();
    let revoked =
        unsafe { limen_server::cross::founding::create(&runtime.units, quiet_listener) }.unwrap();
    let survivor =
        unsafe { limen_server::cross::founding::create(&runtime.units, quiet_survivor) }.unwrap();
    park(runtime, revoked);
    park(runtime, survivor);
    empty(runtime);
    revoke.revoke().unwrap();
    // One periodic visit checks both registered branches on a quiet Tick.
    assert_eq!(service(runtime, &SET), 1);
    finish(runtime, revoked, 5);
    assert_eq!(service(runtime, &SET), 0);
    empty(runtime);
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(false));
    tick.raise_with_permit(root, Slow).unwrap();
    assert_eq!(service(runtime, &SET), 1);
    finish(runtime, survivor, 6);
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(true));
    leaf.release().unwrap();
    parent.release().unwrap();
    for holding in [leaf, parent] {
        derived::discover(records, holding.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    QUIET.acquire(|slot| *slot = None).unwrap();
    empty(runtime);
}
