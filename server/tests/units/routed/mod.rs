//! Service contracts executed with the RV64 owned-root User fixture.
use super::{
    Fast, PAGE, PendPool, RouteGrant, UnitPermit,
    user::{
        BOOT_INPUT, BOOT_OUTPUT, OBSERVER_CASES, OBSERVER_STACK, PAGEABLE_INPUT, PAGEABLE_OUTPUT,
        ROUTE_CASES, identify_entry, pager_image, route_words, stack_alias, submit_entry,
    },
};
use limen_server::cross::continuation::Current;
use metal::boot::treaty::write;

pub(super) mod copy;
pub(super) mod delivery;
mod grant;
mod identify;
mod initial;
pub(super) mod interrupt;
mod pageable;
pub(super) mod payload;
mod race;
mod recall;
mod script;
pub(super) mod sign;
mod submit;

pub(super) use grant::check as check_grants;
pub(super) use identify::check_route;
pub(super) use initial::check as check_initial;
pub(super) use pageable::configure_pageable_calls;
pub(super) use recall::check_recall_wait;
pub(super) use submit::check_submit;

fn set_case_table(address: u64, cases: &[[u64; 10]], limit: u64) {
    assert!(56 + cases.len() as u64 * 80 <= limit - address);
    let offset = ((address - ROUTE_CASES) / 8) as usize;
    unsafe {
        let words = route_words().add(offset);
        words.write(address + 56);
        words.add(1).write(cases.len() as u64);
        words
            .add(7)
            .cast::<[u64; 10]>()
            .copy_from_nonoverlapping(cases.as_ptr(), cases.len());
    }
}
