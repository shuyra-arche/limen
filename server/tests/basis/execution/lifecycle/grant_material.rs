//! Actual shared Pend and relationship material for native Unit and Copy grants.

use super::memory::mapped;
#[cfg(target_arch = "riscv64")]
use super::memory::retirement;
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::ReturnedObject,
        cell::CellPermit,
        flat::FlatPermit,
        pend::{EdgeMaterial, Pend, PendPool, RecordCursor, RecordDiscovery, RetirementProgress},
        unit::{UnitCustody, UnitPermit},
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::{
            Allowance, Config, Initial, MappedStorage, RegionId,
            pool::{GroupId, GroupReceipt, GroupSlot, Pool, Stable},
        },
        platform::boot::treaty::write,
        sync::treaty::{TurnLock, TurnMode::Slow},
    },
};
use limen_treaty::model::{ByteLength, PhysicalRange};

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

type Records = Pool<'static, Stable<Pend<UnitPermit>>>;
type SelectRecords = Pool<'static, Stable<Pend<FlatPermit>>>;
type ReadRecords = Pool<'static, Stable<Pend<CellPermit>>>;
type Edges = Pool<'static, EdgeMaterial>;

static mut RECORD_GROUP: [GroupSlot<'static, Stable<Pend<UnitPermit>>>; 1] = [GroupSlot::EMPTY];
static mut EDGE_GROUP: [GroupSlot<'static, EdgeMaterial>; 1] = [GroupSlot::EMPTY];
static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
static mut EDGES: MaybeUninit<Edges> = MaybeUninit::uninit();
static mut SUPPLY: MaybeUninit<PendPool<UnitPermit>> = MaybeUninit::uninit();
static mut SELECT_GROUP: [GroupSlot<'static, Stable<Pend<FlatPermit>>>; 1] =
    [GroupSlot::EMPTY];
static mut READ_GROUP: [GroupSlot<'static, Stable<Pend<CellPermit>>>; 1] = [GroupSlot::EMPTY];
static mut SELECT_RECORDS: MaybeUninit<SelectRecords> = MaybeUninit::uninit();
static mut READ_RECORDS: MaybeUninit<ReadRecords> = MaybeUninit::uninit();
static mut SELECT_SUPPLY: MaybeUninit<PendPool<FlatPermit>> = MaybeUninit::uninit();
static mut READ_SUPPLY: MaybeUninit<PendPool<CellPermit>> = MaybeUninit::uninit();
static RETURNS: TurnLock<Option<[Return; 4]>> = TurnLock::new(None);

struct Return {
    group: GroupId,
    receipt: GroupReceipt,
    allowance: Allowance,
    region: RegionId,
    physical: PhysicalRange,
}

// SAFETY: the caller provides exclusive, checked conventional RAM with a
// live identity mapping, and has retired all earlier uses of the extent.
#[inline(never)]
unsafe fn install<T>(
    boot: &Boot<'_>,
    scope: PhysicalRange,
    directory: &'static mut [GroupSlot<'static, T>],
) -> (Pool<'static, T>, Return) {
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

/// Called once during exclusive boot. The eight pages fund three typed
/// record groups and one shared relationship group; each has its own
/// original allocator backing. UEFI callers first inspect their Window.
#[inline(never)]
pub(super) unsafe fn prepare(boot: &Boot<'_>, scope: PhysicalRange) {
    assert_eq!(scope.length().get(), 8 * PAGE);
    let split = scope.start().advance(ByteLength::new(4 * PAGE)).unwrap();
    let (unit, copy) = scope.split(split).unwrap();
    let split = unit.start().advance(ByteLength::new(2 * PAGE)).unwrap();
    let (record_scope, edge_scope) = unit.split(split).unwrap();
    let split = copy.start().advance(ByteLength::new(2 * PAGE)).unwrap();
    let (select_scope, read_scope) = copy.split(split).unwrap();
    let (records, record_return) =
        unsafe { install(boot, record_scope, &mut *(&raw mut RECORD_GROUP)) };
    let records = unsafe { (&mut *(&raw mut RECORDS)).write(records) };
    let (edges, edge_return) = unsafe { install(boot, edge_scope, &mut *(&raw mut EDGE_GROUP)) };
    let edges = unsafe { (&mut *(&raw mut EDGES)).write(edges) };
    unsafe { (&mut *(&raw mut SUPPLY)).write(PendPool::new(records, edges)) };
    let (selects, select_return) =
        unsafe { install(boot, select_scope, &mut *(&raw mut SELECT_GROUP)) };
    let selects = unsafe { (&mut *(&raw mut SELECT_RECORDS)).write(selects) };
    let (reads, read_return) = unsafe { install(boot, read_scope, &mut *(&raw mut READ_GROUP)) };
    let reads = unsafe { (&mut *(&raw mut READ_RECORDS)).write(reads) };
    unsafe {
        (&mut *(&raw mut SELECT_SUPPLY)).write(PendPool::new(selects, edges));
        (&mut *(&raw mut READ_SUPPLY)).write(PendPool::new(reads, edges));
    }
    RETURNS
        .acquire(|state| {
            assert!(
                state
                    .replace([record_return, edge_return, select_return, read_return])
                    .is_none()
            );
        })
        .unwrap();
}

pub(super) fn records() -> &'static Records {
    // The exclusive boot initializes this once, before any consumer runs.
    unsafe { (&*(&raw const RECORDS)).assume_init_ref() }
}

pub(super) fn supply() -> &'static PendPool<UnitPermit> {
    unsafe { (&*(&raw const SUPPLY)).assume_init_ref() }
}

pub(super) fn select_records() -> &'static SelectRecords {
    unsafe { (&*(&raw const SELECT_RECORDS)).assume_init_ref() }
}

pub(super) fn read_records() -> &'static ReadRecords {
    unsafe { (&*(&raw const READ_RECORDS)).assume_init_ref() }
}

pub(super) fn select_supply() -> &'static PendPool<FlatPermit> {
    unsafe { (&*(&raw const SELECT_SUPPLY)).assume_init_ref() }
}

pub(super) fn read_supply() -> &'static PendPool<CellPermit> {
    unsafe { (&*(&raw const READ_SUPPLY)).assume_init_ref() }
}

pub(super) fn payload_capacity() -> [usize; 2] {
    [
        select_records().capacity().unwrap().free,
        read_records().capacity().unwrap().free,
    ]
}

fn reclaim_detached<P: Copy + Send + Sync>(supply: &'static PendPool<P>, expected: usize) {
    let mut cursor = RecordCursor::default();
    let mut reclaimed = 0;
    for _ in 0..64 {
        match supply
            .advance_detached_reclamation(&mut cursor, 64)
            .unwrap()
        {
            RetirementProgress::Reclaimed(_) => reclaimed += 1,
            RetirementProgress::More => {}
            RetirementProgress::End => {
                assert_eq!(reclaimed, expected);
                return;
            }
        }
    }
    panic!("original Payload record supply must settle its bounded pass");
}

#[inline(never)]
pub(super) fn reclaim_payload(expected: usize) {
    reclaim_detached(select_supply(), expected);
    reclaim_detached(read_supply(), expected);
}

#[inline(never)]
pub(super) fn reclaim_roots(returned: &ReturnedObject<UnitCustody>, expected: usize) {
    let mut cursor = RecordCursor::default();
    let mut reclaimed = 0;
    for _ in 0..64 {
        match returned.discover_root(supply(), &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) => {
                record.reclaim(Slow).unwrap();
                reclaimed += 1;
            }
            RecordDiscovery::More => {}
            RecordDiscovery::End => {
                assert_eq!(reclaimed, expected);
                return;
            }
        }
    }
    panic!("the original grant supply must settle its bounded pass")
}

fn refund<T>(pool: &Pool<'_, T>, original: Return) {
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
    let [record_return, edge_return, select_return, read_return] =
        RETURNS.acquire(|state| state.take().unwrap()).unwrap();
    refund(select_records(), select_return);
    refund(read_records(), read_return);
    write("TRACE record refund entered\n");
    refund(records(), record_return);
    write("TRACE record refund returned\n");
    let edges = unsafe { (&*(&raw const EDGES)).assume_init_ref() };
    refund(edges, edge_return);
    write("TRACE edge refund returned\n");
}
