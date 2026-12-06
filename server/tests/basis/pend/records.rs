//! One actual typed Pend record group borrowing the caller's shared Edge Pool.
use core::mem::MaybeUninit;
use limen_server::{
    basis::pend::{EdgeMaterial, Pend, PendPool, initial::InitialSpend},
    metal::memory::{
        access::treaty::ram::MappedRange,
        allocator::treaty::{
            AllocationConstruction, Allowance,
            pool::{GroupSlot, Pool, Stable},
        },
    },
};
use limen_treaty::model::PhysicalRange;

#[path = "group.rs"]
mod group;
use group::{Group, group};

type Record<P> = Stable<Pend<P>>;

pub(crate) struct Storage<P: 'static> {
    spending: InitialSpend,
    allocation: AllocationConstruction,
    groups: [GroupSlot<'static, Record<P>>; 1],
    pool: MaybeUninit<Pool<'static, Record<P>>>,
    supply: MaybeUninit<PendPool<P>>,
}

impl<P: Copy + Send + Sync> Storage<P> {
    pub(crate) const fn new() -> Self {
        Self {
            spending: InitialSpend::new(),
            allocation: AllocationConstruction::new(),
            groups: [GroupSlot::EMPTY],
            pool: MaybeUninit::uninit(),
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
        let original = unsafe {
            group(
                allowance,
                physical,
                mapped,
                &self.spending,
                &self.allocation,
                &mut self.groups,
                &mut self.pool,
            )
        };
        let pend = self.supply.write(PendPool::new(original.pool, edges));
        Funding { pend, original }
    }
}

pub(crate) struct Funding<P: 'static> {
    pub(crate) pend: &'static PendPool<P>,
    original: Group<Record<P>>,
}

impl<P> Funding<P> {
    pub(crate) unsafe fn finish(self) {
        unsafe { self.original.finish() };
    }
}
