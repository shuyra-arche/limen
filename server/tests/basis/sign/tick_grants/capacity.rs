//! Failed first and derived issues preserve their receivers and Tick storage.

use super::limen_server::basis::{
    cage::{CageStorage, ObjectSlot},
    sign::{TickOwner, TickPublication},
};
use super::limen_server::{
    basis::{
        pend::DirectSlot,
        sign::{GrantError, SignPermit, SignRights, Tick, TickError, TickGrants},
    },
    cross::sign::Error,
    metal::sync::treaty::TurnMode::Slow,
};
use core::mem::MaybeUninit;

static HOME: CageStorage = CageStorage::new();
static SLOT: ObjectSlot<TickOwner<0>> = ObjectSlot::new();
static OLD_SLOT: ObjectSlot<TickOwner<0>> = ObjectSlot::new();
static ROOT: DirectSlot<SignPermit> = DirectSlot::new();
static RECYCLED: DirectSlot<SignPermit> = DirectSlot::new();
static NEXT: DirectSlot<SignPermit> = DirectSlot::new();
static mut INDEX: TickGrants<2> = TickGrants::new();
static mut PREVIOUS_INDEX: TickGrants<1> = TickGrants::new();
static mut UNFUNDED_INDEX: TickGrants<0> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<0>> = MaybeUninit::uninit();
static mut PREVIOUS: MaybeUninit<Tick<0>> = MaybeUninit::uninit();
static mut UNFUNDED: MaybeUninit<Tick<0>> = MaybeUninit::uninit();

pub(super) fn check() {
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
        unfunded.create_tick(home.directory(), &SLOT, SignRights::ALL, &ROOT, Slow),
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
            &RECYCLED,
            Slow,
        )
        .unwrap();
    assert!(
        supply
            .create_tick(home.directory(), &SLOT, SignRights::ALL, &RECYCLED, Slow)
            .is_err()
    );
    assert_eq!(
        tick.raise_with_permit(old, Slow),
        Err(Error::Tick(TickError::Gone))
    );
    let TickPublication {
        object,
        id,
        holding: root,
        revoker: _,
    } = supply
        .create_tick(home.directory(), &SLOT, SignRights::ALL, &ROOT, Slow)
        .unwrap();
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(false));
    assert!(SLOT.returned().unwrap().is_none());
    // A failed second publication neither consumes a receiver nor resets the level.
    tick.raise_with_permit(root, Slow).unwrap();
    assert!(matches!(
        supply.create_tick(home.directory(), &SLOT, SignRights::ALL, &NEXT, Slow),
        Err(GrantError::Tick(TickError::State))
    ));
    assert_eq!(tick.lower_with_permit(root, Slow), Ok(true));
    assert!(
        tick.derive_permit(root, &RECYCLED, SignRights::RAISE, Slow)
            .is_err()
    );
    assert_eq!(previous.raise_with_permit(old, Slow), Ok(()));

    // Change the Pend generation at exactly the old GrantIndex's address.
    // Its collection must ignore the new, fully live branch.
    old.release().unwrap();
    RECYCLED.reclaim(old.pend_id(), Slow).unwrap();
    let (child, _) = tick
        .derive_permit(root, &RECYCLED, SignRights::RAISE, Slow)
        .unwrap();
    assert_ne!(old.pend_id(), child.pend_id());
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
        tick.derive_permit(root, &NEXT, SignRights::LISTEN, Slow),
        Err(Error::Tick(TickError::Capacity))
    ));
    let first = tick.collect_grants(id, 1).unwrap();
    let second = tick.collect_grants(id, 1).unwrap();
    assert_eq!(first + second, 1);
    let (next, _) = tick
        .derive_permit(root, &NEXT, SignRights::LISTEN, Slow)
        .unwrap();
    assert_eq!(tick.collect_grants(id, usize::MAX), Ok(0));
    root.release().unwrap();
    next.release().unwrap();
    assert_eq!(tick.collect_grants(id, usize::MAX), Ok(2));
    let returned = super::publication::detach(&object, &SLOT);
    returned.take().unwrap().retire().unwrap();
    RECYCLED.reclaim(child.pend_id(), Slow).unwrap();
    NEXT.reclaim(next.pend_id(), Slow).unwrap();
    ROOT.reclaim(root.pend_id(), Slow).unwrap();
    returned.retire(Slow).unwrap();
}
