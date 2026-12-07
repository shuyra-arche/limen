//! Native Copy Payload SELECT and READ grant material.

use super::pend_material::{Return, install, refund};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cell::CellPermit,
        flat::FlatPermit,
        pend::{EdgeMaterial, Pend, PendPool, RecordCursor, RetirementProgress},
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::pool::{GroupSlot, Pool, Stable},
        sync::treaty::TurnLock,
    },
};
use limen_treaty::model::{ByteLength, PhysicalRange};

const PAGE: u64 = 4096;

type SelectRecords = Pool<'static, Stable<Pend<FlatPermit>>>;
type ReadRecords = Pool<'static, Stable<Pend<CellPermit>>>;

static mut SELECT_GROUP: [GroupSlot<'static, Stable<Pend<FlatPermit>>>; 1] = [GroupSlot::EMPTY];
static mut READ_GROUP: [GroupSlot<'static, Stable<Pend<CellPermit>>>; 1] = [GroupSlot::EMPTY];
static mut SELECT_RECORDS: MaybeUninit<SelectRecords> = MaybeUninit::uninit();
static mut READ_RECORDS: MaybeUninit<ReadRecords> = MaybeUninit::uninit();
static mut SELECT_SUPPLY: MaybeUninit<PendPool<FlatPermit>> = MaybeUninit::uninit();
static mut READ_SUPPLY: MaybeUninit<PendPool<CellPermit>> = MaybeUninit::uninit();
static RETURNS: TurnLock<Option<[Return; 2]>> = TurnLock::new(None);

/// The scenario provides four pages for two independent record groups.
#[inline(never)]
pub(super) unsafe fn prepare(
    boot: &Boot<'_>,
    scope: PhysicalRange,
    edges: &'static Pool<'static, EdgeMaterial>,
) {
    assert_eq!(scope.length().get(), 4 * PAGE);
    let split = scope.start().advance(ByteLength::new(2 * PAGE)).unwrap();
    let (select_scope, read_scope) = scope.split(split).unwrap();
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
        .acquire(|state| assert!(state.replace([select_return, read_return]).is_none()))
        .unwrap();
}

fn select_records() -> &'static SelectRecords {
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
pub(super) fn finish() {
    let [select_return, read_return] = RETURNS.acquire(|state| state.take().unwrap()).unwrap();
    refund(select_records(), select_return);
    refund(read_records(), read_return);
}
