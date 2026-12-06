use core::{mem::MaybeUninit, ptr};
use limen_server::metal::platform::boot::treaty as boot_diagnostic;

use limen_server::{
    basis::cage::{self, CageLocator, CageStorage, Cancel, CloseProgress, Segment},
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::{
            Allocation, Allowance, Error as SourceError,
            pool::{
                Error, GroupReceipt, GroupSlot, Pool, ReleaseCursor, ReleaseProgress, Retirement,
                Stable,
            },
        },
        sync::treaty::{TurnLock, TurnMode::Fast, TurnWorkspace},
    },
};
use limen_treaty::model::PhysicalAddress;

use super::{
    foundation::{inspect_budget, reference},
    pool_material::{PAGE, group_extent_at, install_at},
};

const TYPED_BASE: u64 = 0x8420_0000;
const CAGE_BASE: u64 = 0x8430_0000;

type Entry = Stable<TurnLock<usize>>;

static mut GROUPS: [GroupSlot<'static, Entry>; 1] = [GroupSlot::EMPTY];
static mut TYPED: MaybeUninit<Pool<'static, Entry>> = MaybeUninit::uninit();
static mut ALLOCATION: Option<Allocation> = None;
static mut ALLOWANCE: Option<Allowance> = None;
static mut GROUP_RECEIPT: Option<GroupReceipt> = None;

pub(super) fn check(boot: &Boot<'_>) {
    let allocation = unsafe { &mut *(&raw mut ALLOCATION) };
    let allowance = unsafe { &mut *(&raw mut ALLOWANCE) };
    let directory = unsafe { &mut *(&raw mut GROUPS) };
    let receipt = unsafe { &mut *(&raw mut GROUP_RECEIPT) };
    let (pool, group, source) =
        unsafe { install_at(boot, TYPED_BASE, directory, allocation, allowance, receipt) };
    let pool = unsafe { (&mut *(&raw mut TYPED)).write(pool) };
    let physical = group_extent_at(TYPED_BASE);

    let supply = pool.supply(group).unwrap();
    let geometry = supply.geometry;
    assert!(geometry.slots > 1 && geometry.alignment >= core::mem::align_of::<Entry>());
    assert_eq!(geometry.slots * geometry.stride + geometry.tail, PAGE);

    let mut address = None;
    let receiver = TurnLock::new((None, None));
    let mut work = TurnWorkspace::<2>::new();
    for value in [37, 52] {
        let mut plan = work.plan();
        plan.insert(&receiver).unwrap();
        pool.plan(&mut plan).unwrap();
        plan.acquire(Fast, |held| {
            pool.reserve_held(held, &receiver, |record| &mut record.0)
                .unwrap();
        })
        .unwrap();

        let mut plan = work.plan();
        plan.insert(&receiver).unwrap();
        let reserved = plan
            .acquire(Fast, |held| {
                held.access(&receiver).unwrap().0.take().unwrap()
            })
            .unwrap();
        let prepared = reserved.initialize(Stable::new(TurnLock::new(value)));
        let mut plan = work.plan();
        plan.insert(&receiver).unwrap();
        pool.plan(&mut plan).unwrap();
        plan.acquire(Fast, |held| {
            prepared
                .publish_held(held, &receiver, |record| &mut record.1)
                .ok()
                .unwrap();
        })
        .unwrap();

        let mut plan = work.plan();
        plan.insert(&receiver).unwrap();
        let object = plan
            .acquire(Fast, |held| {
                held.access(&receiver).unwrap().1.take().unwrap()
            })
            .unwrap();
        let original = object.stabilize();
        let reference = reference(&original);
        let entry = reference.get();
        let current = ptr::from_ref(entry).addr();
        assert!(physical.contains(PhysicalAddress::new(current as u64)));
        assert_eq!(*address.get_or_insert(current), current);
        assert_eq!(entry.acquire(|current| *current), Ok(value));
        let detached = original.detach();
        let mut reclaim = None;
        let (detached, error) = detached.claim(&mut reclaim).err().unwrap();
        assert_eq!(error, Error::References);
        drop(reference);
        detached.claim(&mut reclaim).ok().unwrap();
        let vacant = reclaim.unwrap().destroy().ok().unwrap();
        if value == 37 {
            vacant.release().ok().unwrap();
        } else {
            assert_eq!(
                pool.release_destroyed(&mut ReleaseCursor::default(), 1),
                Ok(ReleaseProgress::Released)
            );
            assert_eq!(vacant.release().err().unwrap().1, Error::Stale);
        }
    }
    assert_eq!(pool.capacity().unwrap().free, geometry.slots);
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((PAGE as u64, 0))
    );
    let owner = allowance.as_ref().unwrap();
    assert_eq!(owner.balance().unwrap().occupied().get(), PAGE as u64);
    assert_eq!(pool.shut(group), Ok(physical));
    assert_eq!(pool.capacity().unwrap().bytes, PAGE);
    let Retirement::Shutting(group, scope) = pool.retirement(&mut 0, 1).unwrap() else {
        panic!("shut group missing from the Pool directory");
    };
    assert_eq!(scope, physical);
    // Bare RV64 has no active translation for the group, and the original
    // consumer has released every software reference. No device used it.
    unsafe { pool.begin_return(group, Fast) }.unwrap();
    let Retirement::Returning(group) = pool.retirement(&mut 0, 1).unwrap() else {
        panic!("returning group missing from the Pool directory");
    };
    let result = source.finish_return(supply.retirement, Fast).unwrap();
    assert_eq!(pool.finish_return(group, Fast), Ok(result));
    assert_eq!(result.allocation, supply.allocation);
    assert_eq!(result.physical, physical);
    assert_eq!(pool.finish_return(group, Fast), Ok(result));
    assert_eq!(
        source.finish_return(supply.retirement, Fast),
        Err(SourceError::Stale)
    );
    assert_eq!(owner.balance().unwrap().occupied().get(), 0);
    assert_eq!(pool.capacity().unwrap().bytes, 0);
    receipt.as_ref().unwrap().acknowledge(pool).unwrap();
    assert_eq!(pool.finish_return(group, Fast), Err(Error::Stale));
    boot_diagnostic::write("PASS typed-pool mapped=1 slots=1 reuse=1 joint=1 stable=1 refund=1\n");
    check_cage(boot);
}

static CAGE: CageStorage = CageStorage::new();
static mut CAGE_GROUPS: [GroupSlot<'static, Segment>; 1] = [GroupSlot::EMPTY];
static mut CAGE_POOL: MaybeUninit<Pool<'static, Segment>> = MaybeUninit::uninit();

fn with_cage_borrows(cage: CageLocator, count: usize, check: impl FnOnce()) {
    if count == 0 {
        check();
    } else {
        cage.with_borrow(|| with_cage_borrows(cage, count - 1, check))
            .unwrap();
    }
}

#[inline(never)]
fn check_cage(boot: &Boot<'_>) {
    let physical = group_extent_at(CAGE_BASE);
    let mut allocation = None;
    let mut allowance = None;
    let mut receipt = None;
    let groups = unsafe { &mut *(&raw mut CAGE_GROUPS) };
    let (pool, group, source) = unsafe {
        install_at(
            boot,
            CAGE_BASE,
            groups,
            &mut allocation,
            &mut allowance,
            &mut receipt,
        )
    };
    let pool = unsafe { (&mut *(&raw mut CAGE_POOL)).write(pool) };
    let original = pool.supply(group).unwrap();
    let cage = CAGE.create().unwrap();
    let mut receipts = [None; 6];
    for position in &mut receipts[..4] {
        *position = Some(cage.reserve().unwrap());
    }
    assert_eq!(cage.reserve(), Err(cage::Error::Capacity));
    // Occupy the real Pool so failure cannot enlarge the resident table.
    let mut temporary = [const { None }; 32];
    let temporary = &mut temporary[..original.geometry.slots];
    for position in &mut *temporary {
        pool.reserve(position).unwrap();
    }
    assert_eq!(cage.supply(pool, Fast), Err(cage::Error::Pool(Error::Full)));
    assert_eq!(cage.reserve(), Err(cage::Error::Capacity));
    for position in temporary {
        position.take().unwrap().cancel().ok().unwrap();
    }
    cage.supply(pool, Fast).unwrap();
    assert_eq!(pool.capacity().unwrap().free + 1, original.geometry.slots);
    assert_eq!(cage.supply(pool, Fast), Err(cage::Error::Capacity));
    for position in &mut receipts[4..] {
        *position = Some(cage.reserve().unwrap());
    }
    assert_eq!(cage.reserve(), Err(cage::Error::Capacity));
    assert_eq!(pool.shut(group), Err(Error::Busy));

    let cage_ref = cage.reference();
    let observer = cage.receipts();
    with_cage_borrows(cage_ref, 16, || {
        assert_eq!(cage_ref.with_borrow(|| ()), Err(cage::Error::References));
        cage.begin_close().unwrap();
        assert_eq!(cage.supply(pool, Fast), Err(cage::Error::Shutting));
        let successor = CAGE.resume_close().unwrap().unwrap();
        for _ in 0..7 {
            assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
        }
        assert_eq!(cage_ref.counts(), Ok((0, 16)));
    });
    let successor = CAGE.resume_close().unwrap().unwrap();
    for receive in receipts.into_iter().flatten() {
        assert_eq!(observer.cancel(receive), Ok(Cancel::Cancelled));
        observer.forget(receive).unwrap();
    }
    for _ in 0..6 {
        assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(successor.advance_close(Fast), Ok(CloseProgress::Retired));
    assert_eq!(pool.capacity().unwrap().free, original.geometry.slots);
    let next = CAGE.create().unwrap();
    assert_ne!(next.reference().id(), cage_ref.id());
    assert_eq!(cage_ref.counts(), Err(cage::Error::Gone));
    next.begin_close().unwrap();
    for _ in 0..8 {
        assert_eq!(next.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(next.advance_close(Fast), Ok(CloseProgress::Retired));

    // The original Pool and allocator complete the physical return after
    // the Cage has retired. No processor or device used the identity view.
    let allowance = allowance.unwrap();
    assert_eq!(allowance.balance().unwrap().occupied().get(), PAGE as u64);
    assert_eq!(pool.shut(group), Ok(physical));
    unsafe { pool.begin_return(group, Fast) }.unwrap();
    let Retirement::Returning(group) = pool.retirement(&mut 0, 1).unwrap() else {
        panic!("missing original Cage supply return");
    };
    let returned = source.finish_return(original.retirement, Fast).unwrap();
    assert_eq!(returned.allocation, original.allocation);
    assert_eq!(returned.physical, physical);
    assert_eq!(pool.finish_return(group, Fast), Ok(returned));
    assert_eq!(pool.capacity().unwrap().bytes, 0);
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
    receipt.as_ref().unwrap().acknowledge(pool).unwrap();
    boot_diagnostic::write("PASS cage-supply capacity=1 recovery=1 refund=1\n");
}
