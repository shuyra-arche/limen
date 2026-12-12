//! Actual typed authorization material for the Recoverable Flat fixture.

use super::{ContentEvidencePermit, PAGE, flat};
use core::mem::MaybeUninit;
#[path = "../../../../basis/pend/group.rs"]
mod group;
use group::{Group, group};
use metal::model::{ByteLength, PhysicalAddress, PhysicalRange};
use {
    limen_server::{
        basis::pend::{EdgeMaterial, Pend, PendPool, RecordCursor, RetirementProgress},
        utils::allocator::treaty::{Allowance, pool::Stable},
    },
    metal::memory::access::treaty::ram::MappedRange,
};

type Records<P> = Stable<Pend<P>>;

use limen_server::entry::boot::metadata::Storage;
static mut RECOVERY: Storage<Records<flat::RecoveryPermit>> = Storage::new();
static mut EVIDENCE: Storage<Records<ContentEvidencePermit>> = Storage::new();
static mut EDGES: Storage<EdgeMaterial> = Storage::new();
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
    let records = unsafe { group(&mut *(&raw mut RECOVERY), allowance, page(0), mapped) };
    let proofs = unsafe { group(&mut *(&raw mut EVIDENCE), allowance, page(1), mapped) };
    let edges = unsafe { group(&mut *(&raw mut EDGES), allowance, page(2), mapped) };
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
