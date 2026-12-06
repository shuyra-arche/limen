//! Real metadata allocation, installation and exact native return of a Pool group.
use core::mem::MaybeUninit;
use limen_server::{
    basis::pend::initial::{Handle, Initial, InitialSpend, Revoker},
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{
                AllocationConstruction, Allowance, LookupObservation, MappedStorage, RamPurpose,
                Request, Search,
                pool::{GroupId, GroupReceipt, GroupSlot, Pool},
            },
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{Alignment, ByteLength, PhysicalRange};

const PAGE: u64 = 4096;

pub(crate) struct Group<T: 'static> {
    pub(crate) pool: &'static Pool<'static, T>,
    group: GroupId,
    receipt: GroupReceipt,
    spending: Handle,
    closing: Revoker,
}

impl<T> Group<T> {
    pub(crate) unsafe fn finish(self) {
        self.pool.shut(self.group).unwrap();
        unsafe { self.pool.begin_return(self.group, Fast) }.unwrap();
        self.pool.finish_return(self.group, Fast).unwrap();
        self.receipt.acknowledge(self.pool).unwrap();
        self.closing.revoke().unwrap();
        self.spending.release().unwrap();
    }
}

// Each group is backed by its own actual metadata allocation. The caller
// keeps the fixture's qualified writable mapping and exclusive ownership.
#[inline(never)]
pub(crate) unsafe fn group<T>(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    spending_position: &'static InitialSpend,
    construction: &'static AllocationConstruction,
    directory: &'static mut [GroupSlot<'static, T>],
    storage: &'static mut MaybeUninit<Pool<'static, T>>,
) -> Group<T> {
    let mut spending = None;
    let mut closing = None;
    unsafe {
        spending_position.publish_initial(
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

