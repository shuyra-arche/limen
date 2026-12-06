//! Independently funded Cell authorization records and Edge supply.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cell::CellPermit,
        pend::{EdgeMaterial, Pend, PendPool, initial::InitialSpend},
    },
    metal::memory::{
        access::treaty::ram::MappedRange,
        allocator::treaty::{
            AllocationConstruction, Allowance,
            pool::{GroupSlot, Pool, Stable},
        },
    },
};
use limen_treaty::model::{ByteLength, PhysicalRange};
#[path = "../pend/group.rs"]
mod group;
use group::{Group, group};

type Records = Stable<Pend<CellPermit>>;

static SPENDING: [InitialSpend; 2] = [const { InitialSpend::new() }; 2];
static ALLOCATIONS: [AllocationConstruction; 2] = [const { AllocationConstruction::new() }; 2];
static mut RECORD_GROUPS: [GroupSlot<'static, Records>; 1] = [GroupSlot::EMPTY];
static mut EDGE_GROUPS: [GroupSlot<'static, EdgeMaterial>; 1] = [GroupSlot::EMPTY];
static mut RECORD_POOL: MaybeUninit<Pool<'static, Records>> = MaybeUninit::uninit();
static mut EDGE_POOL: MaybeUninit<Pool<'static, EdgeMaterial>> = MaybeUninit::uninit();
static mut PEND: MaybeUninit<PendPool<CellPermit>> = MaybeUninit::uninit();

pub(crate) struct Funding {
    pub pend: &'static PendPool<CellPermit>,
    records: Group<Records>,
    edges: Group<EdgeMaterial>,
}

impl Funding {
    /// All authorization holdings and original registrations must have left.
    pub(crate) unsafe fn finish(self) {
        unsafe {
            self.records.finish();
            self.edges.finish();
        }
    }
}

/// The native caller owns the two actual mapped metadata pages exclusively.
#[inline(never)]
pub(crate) unsafe fn fund(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> Funding {
    assert_eq!(physical.length(), ByteLength::new(8192));
    let middle = physical.start().advance(ByteLength::new(4096)).unwrap();
    let (records, edges) = physical.split(middle).unwrap();
    let records = unsafe {
        group(
            allowance,
            records,
            mapped,
            &SPENDING[0],
            &ALLOCATIONS[0],
            &mut *(&raw mut RECORD_GROUPS),
            &mut *(&raw mut RECORD_POOL),
        )
    };
    let edges = unsafe {
        group(
            allowance,
            edges,
            mapped,
            &SPENDING[1],
            &ALLOCATIONS[1],
            &mut *(&raw mut EDGE_GROUPS),
            &mut *(&raw mut EDGE_POOL),
        )
    };
    let pend = unsafe { (&mut *(&raw mut PEND)).write(PendPool::new(records.pool, edges.pool)) };
    Funding {
        pend,
        records,
        edges,
    }
}
