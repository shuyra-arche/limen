//! Native Pend material and independently returned relationship supply.

use super::memory::mapped;
#[cfg(target_arch = "riscv64")]
use super::memory::retirement;
use core::mem::MaybeUninit;
use metal::model::{ByteLength, PhysicalRange};
use {
    limen_server::{
        basis::pend::EdgeMaterial,
        entry::boot::Boot,
        utils::{
            allocator::treaty::{
                Allowance, Config, Initial, MappedStorage, RegionId,
                pool::{GroupId, GroupReceipt, GroupSlot, Pool},
            },
            sync::treaty::{TurnLock, TurnMode::Slow},
        },
    },
    metal::boot::treaty::write,
};

const PAGE: u64 = 4096;
const CONFIG: Config = Config {
    granule: ByteLength::new(PAGE),
    maximum: ByteLength::new(PAGE),
    regions: 1,
    grains: 1,
    roots: 1,
    allocations: 1,
    returns: 2,
    allowances: 1,
    edits: 2,
};

type Edges = Pool<'static, EdgeMaterial>;

static mut EDGE_GROUP: [GroupSlot<'static, EdgeMaterial>; 1] = [GroupSlot::EMPTY];
static mut EDGES: MaybeUninit<Edges> = MaybeUninit::uninit();
static RETURN: TurnLock<Option<Return>> = TurnLock::new(None);

pub(super) struct Return {
    group: GroupId,
    receipt: GroupReceipt,
    allowance: Allowance,
    region: RegionId,
    physical: PhysicalRange,
}

// SAFETY: the caller provides exclusive, checked conventional RAM with a
// live identity mapping, and has retired all earlier uses of the extent.
#[inline(never)]
pub(super) unsafe fn install<T>(
    boot: &Boot<'_>,
    scope: PhysicalRange,
    directory: &'static mut [GroupSlot<'static, T>],
) -> (Pool<'static, T>, Return) {
    assert_eq!(scope.length().get(), 2 * PAGE);
    #[cfg(target_arch = "riscv64")]
    let evidence = retirement(boot, scope);
    #[cfg(target_os = "uefi")]
    let evidence = {
        use limen_server::entry::boot::{Condition, Retirement};

        let mut evidence = Retirement::new(scope);
        // The enclosing Window inspection established the current mapping
        // and final conventional memory for this private subextent.
        unsafe {
            evidence.record(Condition::NoEarlyBorrow);
            evidence.record(Condition::TranslationRetired);
            evidence.record(Condition::DevicesIsolated);
        }
        evidence
    };
    let middle = scope.start().advance(ByteLength::new(PAGE)).unwrap();
    let (backing, physical) = scope.split(middle).unwrap();
    let mut geometry = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut geometry)
        .unwrap();
    assert!(regions.entries().map(|region| region.physical).eq([scope]));
    let mut root = Some(unsafe { mapped(backing) });
    let mut allocation = None;
    let mut allowance = None;
    unsafe {
        regions.allocator(
            &mut root,
            CONFIG,
            PAGE,
            &mut allowance,
            &mut [Initial::new(physical, &mut allocation)],
        )
    }
    .unwrap()
    .unwrap();
    let allocation = allocation.unwrap();
    let region = allocation.region();
    let mut paired = Some(
        unsafe { MappedStorage::prepare(allocation, mapped(physical)) }
            .ok()
            .unwrap(),
    );
    let pool = Pool::new(directory).unwrap();
    let mut receipt = None;
    let group = unsafe { pool.install(&mut paired, &mut receipt) }.unwrap();
    assert!(root.is_none() && paired.is_none());
    (
        pool,
        Return {
            group,
            receipt: receipt.unwrap(),
            allowance: allowance.unwrap(),
            region,
            physical,
        },
    )
}

/// Called once during exclusive boot with the original two-page Edge supply.
#[inline(never)]
pub(super) unsafe fn prepare(boot: &Boot<'_>, scope: PhysicalRange) -> &'static Edges {
    let (edges, original) = unsafe { install(boot, scope, &mut *(&raw mut EDGE_GROUP)) };
    let edges = unsafe { (&mut *(&raw mut EDGES)).write(edges) };
    RETURN
        .acquire(|state| assert!(state.replace(original).is_none()))
        .unwrap();
    edges
}

pub(super) fn refund<T>(pool: &Pool<'_, T>, original: Return) {
    let supplied = pool.supply(original.group).unwrap();
    assert_eq!(pool.shut(original.group), Ok(original.physical));
    // All published objects and their plan/ordinary references have left.
    // The fixture has no other access or device owner for this mapping.
    unsafe { pool.begin_return(original.group, Slow) }.unwrap();
    let returned = pool.finish_return(original.group, Slow).unwrap();
    assert_eq!(returned.allocation, supplied.allocation);
    assert_eq!(returned.physical, original.physical);
    original.receipt.acknowledge(pool).unwrap();
    assert_eq!(original.allowance.balance().unwrap().occupied().get(), 0);
    original
        .allowance
        .shut(Some(original.region), Slow)
        .unwrap();
    original.allowance.reclaim(Slow).ok().unwrap();
}

#[inline(never)]
pub(super) fn finish() {
    let original = RETURN.acquire(|state| state.take().unwrap()).unwrap();
    let edges = unsafe { (&*(&raw const EDGES)).assume_init_ref() };
    refund(edges, original);
    write("TRACE edge refund returned\n");
}
