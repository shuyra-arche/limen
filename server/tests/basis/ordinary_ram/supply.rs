//! Native Cell record and edge supply, retained by the original test fixture.
use {limen_server::{basis::cell::CellPermit, metal::memory::allocator::treaty::Allowance}, metal::memory::access::treaty::ram::MappedRange};
use metal::model::PhysicalRange;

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
