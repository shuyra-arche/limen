//! Actual typed authorization material for the Recoverable Flat fixture.

use super::{ContentEvidencePermit, PAGE, flat};
use core::mem::MaybeUninit;
use limen_server::{
    basis::pend::{
        EdgeMaterial, Pend, PendPool, RecordCursor, RetirementProgress,
        initial::{Handle, Initial, InitialSpend, Revoker},
    },
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{
                AllocationConstruction, Allowance, LookupObservation, MappedStorage, RamPurpose,
                Request, Search,
                pool::{GroupId, GroupReceipt, GroupSlot, Pool, Stable},
            },
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{Alignment, ByteLength, PhysicalAddress, PhysicalRange};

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

struct Group<T: 'static> {
    pool: &'static Pool<'static, T>,
    group: GroupId,
    receipt: GroupReceipt,
    spending: Handle,
    closing: Revoker,
}

impl<T> Group<T> {
    unsafe fn finish(self) {
        self.pool.shut(self.group).unwrap();
        unsafe { self.pool.begin_return(self.group, Fast) }.unwrap();
        self.pool.finish_return(self.group, Fast).unwrap();
        self.receipt.acknowledge(self.pool).unwrap();
        self.closing.revoke().unwrap();
        self.spending.release().unwrap();
    }
}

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

// Each group is backed by its own actual metadata allocation. The caller
// keeps the fixture's qualified writable mapping and exclusive ownership.
#[inline(never)]
unsafe fn group<T>(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    index: usize,
    directory: &'static mut [GroupSlot<'static, T>],
    storage: &'static mut MaybeUninit<Pool<'static, T>>,
) -> Group<T> {
    let mut spending = None;
    let mut closing = None;
    unsafe {
        SPENDING[index].publish_initial(
            allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            Initial {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        physical,
        None,
        RamPurpose::Metadata,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 1];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Candidate(candidate) => break candidate,
            Search::Pending => {}
            Search::NoRange => panic!("original metadata page is available"),
        }
    };
    let construction = &ALLOCATIONS[index];
    assert_eq!(candidate.physical(), physical);
    let id = spending.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(spending.issue(construction, Fast), Ok(id));
    let mut allocation = None;
    unsafe { construction.take(&mut allocation) }.unwrap();
    let mut material = Some(
        unsafe { MappedStorage::prepare(allocation.take().unwrap(), mapped(physical)) }
            .ok()
            .unwrap(),
    );
    let pool = storage.write(Pool::new(directory).unwrap());
    let mut receipt = None;
    let group = unsafe { pool.install(&mut material, &mut receipt) }.unwrap();
    Group {
        pool,
        group,
        receipt: receipt.unwrap(),
        spending,
        closing: closing.unwrap(),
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
            0,
            &mut *(&raw mut RECOVERY_GROUPS),
            &mut *(&raw mut RECOVERY_POOL),
        )
    };
    let proofs = unsafe {
        group(
            allowance,
            page(1),
            mapped,
            1,
            &mut *(&raw mut EVIDENCE_GROUPS),
            &mut *(&raw mut EVIDENCE_POOL),
        )
    };
    let edges = unsafe {
        group(
            allowance,
            page(2),
            mapped,
            2,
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
