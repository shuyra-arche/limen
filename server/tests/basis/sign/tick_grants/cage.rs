//! Cage handles keep one exact Tick grant across sharing and transfer.
use core::mem::MaybeUninit;

use limen_server::{
    basis::{
        cage::{CageStorage, CloseProgress},
        pend::DirectSlot,
        sign::{SignPermit, SignRights, Tick, TickGrants},
    },
    cross::{cage::CageSource, execution::Error},
    metal::sync::treaty::TurnMode::Slow,
};

static CAGE: CageStorage = CageStorage::new();
static ROOT: DirectSlot<SignPermit> = DirectSlot::new();
static CHILD: DirectSlot<SignPermit> = DirectSlot::new();
static OTHER_ROOT: DirectSlot<SignPermit> = DirectSlot::new();
static mut GRANTS: TickGrants<2> = TickGrants::new();
static mut OTHER_GRANTS: TickGrants<1> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<1, ()>> = MaybeUninit::uninit();
static mut OTHER: MaybeUninit<Tick<1, ()>> = MaybeUninit::uninit();

pub(super) fn check() {
    // Each inventory is installed once, before any holder can name its Tick.
    let tick = unsafe { (&mut *(&raw mut TICK)).write(Tick::with_grants(&mut *(&raw mut GRANTS))) };
    let other =
        unsafe { (&mut *(&raw mut OTHER)).write(Tick::with_grants(&mut *(&raw mut OTHER_GRANTS))) };
    let (id, source, root) = tick.create_tick(SignRights::ALL, &ROOT, Slow).unwrap();
    let (other_id, other_source, other_root) = other
        .create_tick(SignRights::ALL, &OTHER_ROOT, Slow)
        .unwrap();
    let owner = CAGE.create().unwrap();
    let cage = CageSource::from_owner(&owner);
    let receipts = owner.receipts();
    let first = owner.reserve().unwrap();
    let handle = tick
        .share_permit_to_cage(source, &owner, first, Slow)
        .unwrap();
    assert_eq!(receipts.result(first), Ok(Some(handle)));
    receipts.forget(first).unwrap();
    source.release().unwrap();

    // The shared holding must keep the Tick open even when the first holder released.
    tick.collect_grants(id, 2).unwrap();
    assert!(other.raise_with_permit((cage, handle), Slow).is_err());
    assert!(!other.lower_with_permit(other_source, Slow).unwrap());
    let second = owner.reserve().unwrap();
    assert!(
        other
            .transfer_permit_to_cage((cage, handle), &owner, second, Slow)
            .is_err()
    );
    assert_eq!(receipts.result(second), Ok(None));

    let (child, role) = tick
        .derive_permit((cage, handle), &CHILD, SignRights::RAISE, Slow)
        .unwrap();
    let moved = tick
        .transfer_permit_to_cage((cage, handle), &owner, second, Slow)
        .unwrap();
    assert_eq!(receipts.result(second), Ok(Some(moved)));
    assert!(tick.raise_with_permit((cage, handle), Slow).is_err());
    tick.raise_with_permit(child, Slow).unwrap();
    assert_eq!(tick.lower_with_permit(child, Slow), Err(Error::Denied));
    assert!(tick.lower_with_permit((cage, moved), Slow).unwrap());
    assert!(!tick.lower_with_permit((cage, moved), Slow).unwrap());
    receipts.forget(second).unwrap();
    cage.release(moved, Slow).unwrap();
    tick.collect_grants(id, 2).unwrap();

    // The separate RAISE child survives the ancestor's last Release. Its
    // retained revoker still closes the complete authorization chain.
    tick.raise_with_permit(child, Slow).unwrap();
    root.revoke().unwrap();
    assert!(tick.raise_with_permit(child, Slow).is_err());
    tick.collect_grants(id, 2).unwrap();
    tick.retire_tick(id).unwrap();
    child.release().unwrap();
    CHILD.reclaim(role.branch_id(), Slow).unwrap();
    ROOT.reclaim(root.branch_id(), Slow).unwrap();
    other_source.release().unwrap();
    other.collect_grants(other_id, 1).unwrap();
    other.retire_tick(other_id).unwrap();
    OTHER_ROOT.reclaim(other_root.branch_id(), Slow).unwrap();

    owner.begin_close().unwrap();
    for _ in 0..16 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("original Cage still retained");
}
