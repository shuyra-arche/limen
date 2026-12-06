//! Native Cell record and edge supply, retained by the original test fixture.
use limen_server::{
    basis::cell::CellPermit,
    metal::memory::{access::treaty::ram::MappedRange, allocator::treaty::Allowance},
};
use limen_treaty::model::PhysicalRange;

#[path = "../pend/supply.rs"]
mod supply;

static mut STORAGE: supply::Storage<CellPermit> = supply::Storage::new();

pub(crate) unsafe fn fund(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> supply::Funding<CellPermit> {
    unsafe { (&mut *(&raw mut STORAGE)).fund(allowance, physical, mapped) }
}
