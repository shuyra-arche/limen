//! Actual native Unit authority record supply.

use super::pend_material::{Return, install, refund};
use core::mem::MaybeUninit;
use metal::model::PhysicalRange;
use {
    limen_server::{
        basis::{
            pend::{EdgeMaterial, Pend, PendPool},
            unit::UnitPermit,
        },
        entry::boot::Boot,
        utils::{
            allocator::treaty::pool::{GroupSlot, Pool, Stable},
            sync::treaty::TurnLock,
        },
    },
    metal::boot::treaty::write,
};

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

pub(crate) fn supply() -> &'static PendPool<UnitPermit> {
    unsafe { (&*(&raw const SUPPLY)).assume_init_ref() }
}

#[inline(never)]
pub(super) fn finish() {
    let original = RETURN.acquire(|state| state.take().unwrap()).unwrap();
    write("TRACE record refund entered\n");
    refund(records(), original);
    write("TRACE record refund returned\n");
}
