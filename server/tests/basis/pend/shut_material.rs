//! Actual native record supply for independent Shut observation grants.

use super::pend_material::{Return, install, refund};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::Published,
        pend::{EdgeMaterial, Pend, PendId, PendPool, RecordCursor, RecordDiscovery, ShutPermit},
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::pool::{GroupSlot, Pool, Stable},
        sync::treaty::{TurnLock, TurnMode::Slow},
    },
};
use limen_treaty::model::PhysicalRange;

type Records = Pool<'static, Stable<Pend<ShutPermit>>>;

static mut GROUP: [GroupSlot<'static, Stable<Pend<ShutPermit>>>; 1] = [GroupSlot::EMPTY];
static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
static mut SUPPLY: MaybeUninit<PendPool<ShutPermit>> = MaybeUninit::uninit();
static RETURN: TurnLock<Option<Return>> = TurnLock::new(None);

#[inline(never)]
pub(super) unsafe fn prepare(
    boot: &Boot<'_>,
    scope: PhysicalRange,
    edges: &'static Pool<'static, EdgeMaterial>,
) {
    let (records, original) = unsafe { install(boot, scope, &mut *(&raw mut GROUP)) };
    let records = unsafe { (&mut *(&raw mut RECORDS)).write(records) };
    unsafe { (&mut *(&raw mut SUPPLY)).write(PendPool::new(records, edges)) };
    RETURN
        .acquire(|state| assert!(state.replace(original).is_none()))
        .unwrap();
}

fn records() -> &'static Records {
    unsafe { (&*(&raw const RECORDS)).assume_init_ref() }
}

pub(crate) fn supply() -> &'static PendPool<ShutPermit> {
    unsafe { (&*(&raw const SUPPLY)).assume_init_ref() }
}

#[inline(never)]
pub(super) fn finish() {
    let original = RETURN.acquire(|state| state.take().unwrap()).unwrap();
    refund(records(), original);
}

/// Return the observer's actual root through the original publishing object.
#[inline(never)]
pub(crate) fn reclaim_root<T>(object: &Published<T>, original: PendId) {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(supply(), &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => {
                record.reclaim(Slow).unwrap();
                return;
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the original Shut observation root must remain discoverable");
}
