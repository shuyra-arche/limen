//! Native Cell record and edge supply, retained by the original test fixture.
use metal::model::PhysicalRange;
use {
    limen_server::{basis::material::CellPermit, utils::allocator::treaty::Allowance},
    metal::memory::access::treaty::ram::MappedRange,
};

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
