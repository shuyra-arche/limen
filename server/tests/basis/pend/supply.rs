//! Explicit, independently funded native authorization records and Edge supply.
use core::mem::MaybeUninit;
use metal::model::{ByteLength, PhysicalRange};
use {
    limen_server::{
        basis::pend::{EdgeMaterial, Pend, PendPool, initial::InitialSpend},
        utils::allocator::treaty::{
            AllocationConstruction, Allowance,
            pool::{GroupSlot, Pool, Stable},
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};
#[path = "group.rs"]
pub(crate) mod group;
use group::{Group, group};

type Records<P> = Stable<Pend<P>>;

/// One test-owned, one-shot pair of actual metadata group positions.
pub(crate) struct Storage<P: 'static> {
    spending: [InitialSpend; 2],
    allocations: [AllocationConstruction; 2],
    record_groups: [GroupSlot<'static, Records<P>>; 1],
    edge_groups: [GroupSlot<'static, EdgeMaterial>; 1],
    record_pool: MaybeUninit<Pool<'static, Records<P>>>,
    edge_pool: MaybeUninit<Pool<'static, EdgeMaterial>>,
    pend: MaybeUninit<PendPool<P>>,
}

impl<P: Copy + Send + Sync + 'static> Storage<P> {
    pub(crate) const fn new() -> Self {
        Self {
            spending: [const { InitialSpend::new() }; 2],
            allocations: [const { AllocationConstruction::new() }; 2],
            record_groups: [GroupSlot::EMPTY],
            edge_groups: [GroupSlot::EMPTY],
            record_pool: MaybeUninit::uninit(),
            edge_pool: MaybeUninit::uninit(),
            pend: MaybeUninit::uninit(),
        }
    }

    /// The caller exclusively supplies two actual mapped metadata pages.
    #[inline(never)]
    pub(crate) unsafe fn fund(
        &'static mut self,
        allowance: &Allowance,
        physical: PhysicalRange,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    ) -> Funding<P> {
        assert_eq!(physical.length(), ByteLength::new(8192));
        let middle = physical.start().advance(ByteLength::new(4096)).unwrap();
        let (records, edges) = physical.split(middle).unwrap();
        self.spending = [
            InitialSpend::new().within(records),
            InitialSpend::new().within(edges),
        ];
        let records = unsafe {
            group(
                allowance,
                records,
                mapped,
                &self.spending[0],
                &self.allocations[0],
                &mut self.record_groups,
                &mut self.record_pool,
            )
        };
        let edges = unsafe {
            group(
                allowance,
                edges,
                mapped,
                &self.spending[1],
                &self.allocations[1],
                &mut self.edge_groups,
                &mut self.edge_pool,
            )
        };
        let pend = self.pend.write(PendPool::new(records.pool, edges.pool));
        Funding {
            pend,
            records,
            edges,
        }
    }
}

pub(crate) struct Funding<P: 'static> {
    pub pend: &'static PendPool<P>,
    records: Group<Records<P>>,
    pub(crate) edges: Group<EdgeMaterial>,
}

impl<P> Funding<P> {
    /// All holdings and original registrations must have left.
    pub(crate) unsafe fn finish(self) {
        unsafe {
            self.records.finish();
            self.edges.finish();
        }
    }
}
