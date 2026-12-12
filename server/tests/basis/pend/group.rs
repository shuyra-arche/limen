//! Single-page fixture sharing the original Server metadata owner.
use limen_server::{
    entry::boot::metadata,
    utils::allocator::treaty::{Allowance, LookupObservation, pool::Pool},
};
use metal::{
    memory::access::treaty::ram::MappedRange,
    model::{Alignment, PhysicalRange},
};

pub(crate) struct Group<T: 'static> {
    pub(crate) pool: &'static Pool<'static, T>,
    owner: metadata::Group<T>,
}
impl<T> Group<T> {
    pub(crate) unsafe fn finish(mut self) {
        unsafe { self.owner.finish() }.unwrap();
    }
}

#[inline(never)]
pub(crate) unsafe fn group<T>(
    storage: &'static mut metadata::Storage<T>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> Group<T> {
    let mut owner = storage
        .prepare(physical, Alignment::new(4096).unwrap())
        .unwrap();
    let pool =
        unsafe { owner.install(allowance, mapped, &mut [LookupObservation::EMPTY; 3]) }.unwrap();
    Group { pool, owner }
}
