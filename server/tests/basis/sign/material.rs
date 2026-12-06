//! Actual native record supply for managed Tick grants.

use super::pend_material::{Return, install, refund};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        pend::{EdgeMaterial, Pend, PendPool},
        sign::SignPermit,
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::pool::{GroupSlot, Pool, Stable},
        sync::treaty::TurnLock,
    },
};
use limen_treaty::model::PhysicalRange;

type Records = Pool<'static, Stable<Pend<SignPermit>>>;

static mut GROUP: [GroupSlot<'static, Stable<Pend<SignPermit>>>; 1] = [GroupSlot::EMPTY];
static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
static mut SUPPLY: MaybeUninit<PendPool<SignPermit>> = MaybeUninit::uninit();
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

pub(crate) fn records() -> &'static Records {
    unsafe { (&*(&raw const RECORDS)).assume_init_ref() }
}

pub(crate) fn supply() -> &'static PendPool<SignPermit> {
    unsafe { (&*(&raw const SUPPLY)).assume_init_ref() }
}

#[inline(never)]
pub(super) fn finish() {
    let original = RETURN.acquire(|state| state.take().unwrap()).unwrap();
    refund(records(), original);
}
