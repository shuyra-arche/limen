//! Native Unit founding grant material.

use super::pend_material::{Return, install, refund};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::ReturnedObject,
        pend::{EdgeMaterial, Pend, PendPool, RecordCursor, RecordDiscovery},
        unit::{UnitCustody, UnitPermit},
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::pool::{GroupSlot, Pool, Stable},
        platform::boot::treaty::write,
        sync::treaty::{TurnLock, TurnMode::Slow},
    },
};
use limen_treaty::model::PhysicalRange;

type Records = Pool<'static, Stable<Pend<UnitPermit>>>;

static mut RECORD_GROUP: [GroupSlot<'static, Stable<Pend<UnitPermit>>>; 1] = [GroupSlot::EMPTY];
static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
static mut SUPPLY: MaybeUninit<PendPool<UnitPermit>> = MaybeUninit::uninit();
static RETURN: TurnLock<Option<Return>> = TurnLock::new(None);

/// The scenario supplies its own Unit record backing and actual Edge Pool.
#[inline(never)]
pub(super) unsafe fn prepare(
    boot: &Boot<'_>,
    scope: PhysicalRange,
    edges: &'static Pool<'static, EdgeMaterial>,
) {
    let (records, original) = unsafe { install(boot, scope, &mut *(&raw mut RECORD_GROUP)) };
    let records = unsafe { (&mut *(&raw mut RECORDS)).write(records) };
    unsafe { (&mut *(&raw mut SUPPLY)).write(PendPool::new(records, edges)) };
    RETURN
        .acquire(|state| assert!(state.replace(original).is_none()))
        .unwrap();
}

pub(super) fn records() -> &'static Records {
    // The exclusive boot initializes this once, before any consumer runs.
    unsafe { (&*(&raw const RECORDS)).assume_init_ref() }
}

pub(super) fn supply() -> &'static PendPool<UnitPermit> {
    unsafe { (&*(&raw const SUPPLY)).assume_init_ref() }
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

#[inline(never)]
pub(super) fn finish() {
    let original = RETURN.acquire(|state| state.take().unwrap()).unwrap();
    write("TRACE record refund entered\n");
    refund(records(), original);
    write("TRACE record refund returned\n");
}
