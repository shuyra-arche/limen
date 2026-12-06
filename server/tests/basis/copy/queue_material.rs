//! Actual native record supply for Queue management grants.

use super::pend_material::{Return, install, refund};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::Published,
        copy::Permit,
        pend::{EdgeMaterial, Pend, PendId, PendPool, RecordCursor, RecordDiscovery},
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::pool::{GroupSlot, Pool, Stable},
        sync::treaty::{TurnLock, TurnMode},
    },
};
use limen_treaty::model::PhysicalRange;

type Records = Pool<'static, Stable<Pend<Permit>>>;

static mut GROUP: [GroupSlot<'static, Stable<Pend<Permit>>>; 1] = [GroupSlot::EMPTY];
static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
static mut SUPPLY: MaybeUninit<PendPool<Permit>> = MaybeUninit::uninit();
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

pub(crate) fn supply() -> &'static PendPool<Permit> {
    unsafe { (&*(&raw const SUPPLY)).assume_init_ref() }
}

#[inline(never)]
pub(crate) fn reclaim<T>(publication: &Published<T>, original: PendId, mode: TurnMode) {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match publication
            .discover_root(supply(), &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(record) if record.pend_id() == original => {
                record.reclaim(mode).unwrap();
                return;
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Queue root must remain discoverable");
}

#[inline(never)]
pub(super) fn finish() {
    let original = RETURN.acquire(|state| state.take().unwrap()).unwrap();
    let records = unsafe { (&*(&raw const RECORDS)).assume_init_ref() };
    refund(records, original);
}
