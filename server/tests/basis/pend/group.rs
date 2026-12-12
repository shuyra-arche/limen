//! Single-page fixture sharing the original Server metadata owner.
use limen_server::{
    entry::boot::metadata,
    utils::allocator::treaty::{Allowance, LookupObservation, pool::Pool},
};
use metal::{
    memory::access::treaty::ram::MappedRange,
    model::{Alignment, PhysicalRange},
};

pub(crate) struct Storage<T: 'static> {
    group: metadata::Storage<T>,
    owner: core::mem::MaybeUninit<metadata::Group<T>>,
}
impl<T> Storage<T> {
    pub(crate) const fn new() -> Self {
        Self {
            group: metadata::Storage::new(),
            owner: core::mem::MaybeUninit::uninit(),
        }
    }
}

pub(crate) struct Group<T: 'static> {
    pub(crate) pool: &'static Pool<'static, T>,
    owner: &'static mut metadata::Group<T>,
}
impl<T> Group<T> {
    pub(crate) unsafe fn finish(self) {
        unsafe { self.owner.finish() }.unwrap();
    }
}

#[inline(never)]
pub(crate) unsafe fn group<T>(
    storage: &'static mut Storage<T>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> Group<T> {
    let preparation = storage
        .group
        .prepare(physical, Alignment::new(4096).unwrap())
        .unwrap();
    let owner = storage.owner.write(preparation);
    let pool =
        unsafe { owner.install(allowance, mapped, &mut [LookupObservation::EMPTY; 3]) }.unwrap();
    Group { pool, owner }
}
