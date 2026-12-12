//! One actual typed Pend record group borrowing the caller's shared Edge Pool.
use core::mem::MaybeUninit;
use metal::model::PhysicalRange;
use {
    limen_server::{
        basis::pend::{EdgeMaterial, Pend, PendPool},
        utils::allocator::treaty::{
            Allowance,
            pool::{Pool, Stable},
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};

#[path = "group.rs"]
mod group;
use limen_server::entry::boot::metadata;
type Record<P> = Stable<Pend<P>>;

pub(crate) struct Storage<P: 'static> {
    records: metadata::Storage<Record<P>>,
    supply: MaybeUninit<PendPool<P>>,
}

impl<P: Copy + Send + Sync> Storage<P> {
    pub(crate) const fn new() -> Self {
        Self {
            records: metadata::Storage::new(),
            supply: MaybeUninit::uninit(),
        }
    }

    #[inline(never)]
    pub(crate) unsafe fn fund(
        &'static mut self,
        allowance: &Allowance,
        physical: PhysicalRange,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
        edges: &'static Pool<'static, EdgeMaterial>,
    ) -> Funding<P> {
        let original = unsafe { group::group(&mut self.records, allowance, physical, mapped) };
        let pend = self.supply.write(PendPool::new(original.pool, edges));
        Funding { pend, original }
    }
}

pub(crate) struct Funding<P: 'static> {
    pub(crate) pend: &'static PendPool<P>,
    original: group::Group<Record<P>>,
}

impl<P> Funding<P> {
    pub(crate) unsafe fn finish(self) {
        unsafe { self.original.finish() };
    }
}
