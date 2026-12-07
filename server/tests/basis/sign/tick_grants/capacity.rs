//! Failed first and derived issues preserve their receivers and Tick storage.

use super::limen_server::basis::{
    cage::{CageStorage, ObjectSlot},
    sign::{TickOwner, TickPublication},
};
use super::limen_server::{
    basis::{
        pend::{self, HoldingSlot, Pend, PendPool, RootSupply},
        sign::{GrantError, SignPermit, SignRights, Tick, TickError, TickGrants},
    },
    cross::holding::tick::Error,
    metal::{
        memory::allocator::treaty::pool::{self, Pool, Reservation, Stable},
        sync::treaty::TurnMode::Slow,
    },
};
use core::mem::MaybeUninit;

static HOME: CageStorage = CageStorage::new();
static SLOT: ObjectSlot<TickOwner<0>> = ObjectSlot::new();
static OLD_SLOT: ObjectSlot<TickOwner<0>> = ObjectSlot::new();
static ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();
static RECYCLED: HoldingSlot<SignPermit> = HoldingSlot::new();
static NEXT: HoldingSlot<SignPermit> = HoldingSlot::new();
static mut INDEX: TickGrants<2> = TickGrants::new();
static mut PREVIOUS_INDEX: TickGrants<1> = TickGrants::new();
static mut UNFUNDED_INDEX: TickGrants<0> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<0>> = MaybeUninit::uninit();
static mut PREVIOUS: MaybeUninit<Tick<0>> = MaybeUninit::uninit();
static mut UNFUNDED: MaybeUninit<Tick<0>> = MaybeUninit::uninit();

type Record = Stable<Pend<SignPermit>>;

#[inline(never)]
fn exhausted<R>(backing: &'static Pool<'static, Record>, operation: impl FnOnce() -> R) -> R {
    const MAX: usize = 4096 / size_of::<Record>();
    let mut reserved: [Option<Reservation<'static, 'static, Record>>; MAX] = [const { None }; MAX];
    let capacity = backing.capacity().unwrap().free;
    assert!(capacity > 0 && capacity <= reserved.len());
    for slot in &mut reserved[..capacity] {
        backing.reserve(slot).unwrap();
    }
    let result = operation();
    assert_eq!(backing.capacity().unwrap().free, 0);
    for slot in &mut reserved[..capacity] {
        slot.take().unwrap().cancel().ok().unwrap();
    }
    assert_eq!(backing.capacity().unwrap().free, capacity);
    result
}

pub(super) fn check(
    records: &'static PendPool<SignPermit>,
    backing: &'static Pool<'static, Record>,
) {
    // Each test binary calls this scenario once on its established executor:
    // the native dispatcher or the controlled Host synchronization fixture.
    let home = HOME.create().unwrap();
    let supply = unsafe { Tick::with_grants(&mut *(&raw mut TICK), &mut *(&raw mut INDEX)) };
    let tick = supply.source();
    let previous_supply =
        unsafe { Tick::with_grants(&mut *(&raw mut PREVIOUS), &mut *(&raw mut PREVIOUS_INDEX)) };
    let previous = previous_supply.source();
    let unfunded =
        unsafe { Tick::with_grants(&mut *(&raw mut UNFUNDED), &mut *(&raw mut UNFUNDED_INDEX)) };
    assert!(matches!(
        unfunded.create_tick(
            home.directory(),
            &SLOT,
            SignRights::ALL,
            RootSupply::new(records, &ROOT),
            Slow
        ),
        Err(GrantError::Tick(TickError::Capacity))
    ));
    let TickPublication {
        object: old_object,
        id: old_id,
        holding: old,
        revoker: _,
    } = previous_supply
        .create_tick(
            home.directory(),
            &OLD_SLOT,
            SignRights::ALL,
            RootSupply::new(records, &RECYCLED),
            Slow,
        )
        .unwrap();
    assert!(
        supply
            .create_tick(
                home.directory(),
                &SLOT,
                SignRights::ALL,
                RootSupply::new(records, &RECYCLED),
                Slow
            )
            .is_err()
    );
    assert_eq!(
        tick.raise_with_permit(old, Slow),
        Err(Error::Tick(TickError::Gone))
    );
    // Actual record exhaustion, unlike a missing grant-index entry, must
    // leave all participants in the first publication available for retry.
    assert!(matches!(
        exhausted(backing, || supply.create_tick(
            home.directory(),
            &SLOT,
            SignRights::ALL,
            RootSupply::new(records, &ROOT),
            Slow,
        )),
        Err(GrantError::Pend(pend::Error::Pool(pool::Error::Full)))
    ));
    assert!(SLOT.returned().unwrap().is_none());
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
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(false));
    assert!(SLOT.returned().unwrap().is_none());
    // A failed second publication neither consumes a receiver nor resets the level.
    tick.raise_with_permit(root, Slow).unwrap();
    assert!(matches!(
        supply.create_tick(
            home.directory(),
            &SLOT,
            SignRights::ALL,
            RootSupply::new(records, &NEXT),
            Slow
        ),
        Err(GrantError::Tick(TickError::State))
    ));
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(true));
    assert!(
        tick.derive_permit(root, records, &RECYCLED, SignRights::RAISE, Slow)
            .is_err()
    );
    assert_eq!(previous.raise_with_permit(old, Slow), Ok(()));

    // Reuse the exact holding position before returning its original root.
    // The old GrantIndex must never collect the new, fully live branch.
    old.release().unwrap();
    let old_record = super::publication::root(&old_object, records, old.pend_id());
    assert!(matches!(
        exhausted(backing, || tick.derive_permit(
            root,
            records,
            &RECYCLED,
            SignRights::RAISE,
            Slow
        )),
        Err(Error::Pend(pend::Error::Pool(pool::Error::Full)))
    ));
    let (child, _) = tick
        .derive_permit(root, records, &RECYCLED, SignRights::RAISE, Slow)
        .unwrap();
    assert_ne!(old.pend_id(), child.pend_id());
    old_record.reclaim(Slow).unwrap();
    assert_eq!(previous.collect_grants(old_id, 1), Ok(1));
    let returned = super::publication::detach(&old_object, &OLD_SLOT);
    returned.take().unwrap().retire().unwrap();
    returned.retire(Slow).unwrap();
    assert!(tick.raise_with_permit(old, Slow).is_err());
    tick.raise_with_permit(child, Slow).unwrap();
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(true));

    child.release().unwrap();
    assert_eq!(tick.collect_grants(id, 0), Ok(0));
    assert!(matches!(
        tick.derive_permit(root, records, &NEXT, SignRights::LISTEN, Slow),
        Err(Error::Tick(TickError::Capacity))
    ));
    let first = tick.collect_grants(id, 1).unwrap();
    let second = tick.collect_grants(id, 1).unwrap();
    assert_eq!(first + second, 1);
    let (next, _) = tick
        .derive_permit(root, records, &NEXT, SignRights::LISTEN, Slow)
        .unwrap();
    assert_eq!(tick.collect_grants(id, usize::MAX), Ok(0));
    root.release().unwrap();
    next.release().unwrap();
    assert_eq!(tick.collect_grants(id, usize::MAX), Ok(2));
    let returned = super::publication::detach(&object, &SLOT);
    returned.take().unwrap().retire().unwrap();
    for holding in [child, next] {
        super::derived::discover(records, holding.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    super::publication::root(&object, records, root.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
}
