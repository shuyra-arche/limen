//! Actual typed authorization material for the Recoverable Flat fixture.

use super::{ContentEvidencePermit, PAGE, flat};
use core::mem::MaybeUninit;
#[path = "../../../../basis/pend/group.rs"]
mod group;
use group::{Group, group};
use limen_server::{
    basis::pend::{
        EdgeMaterial, Pend, PendPool, RecordCursor, RetirementProgress,
        initial::InitialSpend,
    },
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{
                AllocationConstruction, Allowance,
                pool::{GroupSlot, Pool, Stable},
            },
        },
    },
};
use limen_treaty::model::{ByteLength, PhysicalAddress, PhysicalRange};

type Records<P> = Stable<Pend<P>>;

static SPENDING: [InitialSpend; 3] = [const { InitialSpend::new() }; 3];
static ALLOCATIONS: [AllocationConstruction; 3] = [const { AllocationConstruction::new() }; 3];

static mut RECOVERY_GROUPS: [GroupSlot<'static, Records<flat::RecoveryPermit>>; 1] =
    [GroupSlot::EMPTY];
static mut EVIDENCE_GROUPS: [GroupSlot<'static, Records<ContentEvidencePermit>>; 1] =
    [GroupSlot::EMPTY];
static mut EDGE_GROUPS: [GroupSlot<'static, EdgeMaterial>; 1] = [GroupSlot::EMPTY];
static mut RECOVERY_POOL: MaybeUninit<Pool<'static, Records<flat::RecoveryPermit>>> =
    MaybeUninit::uninit();
static mut EVIDENCE_POOL: MaybeUninit<Pool<'static, Records<ContentEvidencePermit>>> =
    MaybeUninit::uninit();
static mut EDGE_POOL: MaybeUninit<Pool<'static, EdgeMaterial>> = MaybeUninit::uninit();
static mut RECOVERY_SUPPLY: MaybeUninit<PendPool<flat::RecoveryPermit>> = MaybeUninit::uninit();
static mut EVIDENCE_SUPPLY: MaybeUninit<PendPool<ContentEvidencePermit>> = MaybeUninit::uninit();

pub(super) struct Funding {
    pub recovery: &'static PendPool<flat::RecoveryPermit>,
    pub evidence: &'static PendPool<ContentEvidencePermit>,
    records: Group<Records<flat::RecoveryPermit>>,
    proofs: Group<Records<ContentEvidencePermit>>,
    edges: Group<EdgeMaterial>,
}

pub(super) fn drain<P: Copy + Send + Sync>(supply: &'static PendPool<P>) -> usize {
    let mut cursor = RecordCursor::default();
    let mut count = 0;
    for _ in 0..128 {
        match supply
            .advance_detached_reclamation(&mut cursor, 64)
            .unwrap()
        {
            RetirementProgress::Reclaimed(_) => count += 1,
            RetirementProgress::More => {}
            RetirementProgress::End => return count,
        }
    }
    panic!("original Pool discovery did not finish");
}

impl Funding {
    pub(super) unsafe fn finish(self) {
        drain(self.recovery);
        drain(self.evidence);
        unsafe {
            self.records.finish();
            self.proofs.finish();
            self.edges.finish();
        }
    }
}

/// Called once by the native fixture with three distinct, mapped pages.
#[inline(never)]
pub(super) unsafe fn fund(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> Funding {
    assert_eq!(physical.length(), ByteLength::new(3 * PAGE));
    let start = physical.start().get();
    let page = |index: u64| {
        PhysicalRange::new(
            PhysicalAddress::new(start + index * PAGE),
            PhysicalAddress::new(start + (index + 1) * PAGE),
        )
        .unwrap()
    };
    let records = unsafe {
        group(
            allowance,
            page(0),
            mapped,
            &SPENDING[0],
            &ALLOCATIONS[0],
            &mut *(&raw mut RECOVERY_GROUPS),
            &mut *(&raw mut RECOVERY_POOL),
        )
    };
    let proofs = unsafe {
        group(
            allowance,
            page(1),
            mapped,
            &SPENDING[1],
            &ALLOCATIONS[1],
            &mut *(&raw mut EVIDENCE_GROUPS),
            &mut *(&raw mut EVIDENCE_POOL),
        )
    };
    let edges = unsafe {
        group(
            allowance,
            page(2),
            mapped,
            &SPENDING[2],
            &ALLOCATIONS[2],
            &mut *(&raw mut EDGE_GROUPS),
            &mut *(&raw mut EDGE_POOL),
        )
    };
    assert!(records.pool.capacity().unwrap().free >= flat::RECOVERY_ROLE_COUNT);
    assert!(proofs.pool.capacity().unwrap().free >= 6);
    let recovery = unsafe {
        (&mut *(&raw mut RECOVERY_SUPPLY)).write(PendPool::new(records.pool, edges.pool))
    };
    let evidence =
        unsafe { (&mut *(&raw mut EVIDENCE_SUPPLY)).write(PendPool::new(proofs.pool, edges.pool)) };
    Funding {
        recovery,
        evidence,
        records,
        proofs,
        edges,
    }
}
