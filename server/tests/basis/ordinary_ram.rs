//! Publish an exact ordinary Cell from a guest's retained RAM allocation.
use limen_server::{
    basis::{
        cell::{self, CellConstruction, CellId, CellSlot},
        pend::initial::{Initial as InitialPend, InitialSpend},
    },
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, LookupObservation, MappedStorage,
                RamPurpose, Request, Search,
            },
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{Alignment, ByteLength, PhysicalRange};

/// Obtain and publish an ordinary RAM Cell. Each construction
/// has its own original spending holding and allocation receiver; the
/// stable CellSlot is reused only after the previous source is settled.
#[inline(never)]
pub(crate) unsafe fn publish_data(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellSlot,
    space: &'static InitialSpend,
    construction: &'static AllocationConstruction,
    authority: &'static CellConstruction,
) -> (CellId, AllocationId) {
    unsafe {
        publish_initialized(
            allowance,
            physical,
            mapped,
            slot,
            space,
            construction,
            authority,
            None,
        )
    }
}

#[inline(never)]
pub(crate) unsafe fn publish_initialized(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellSlot,
    space: &'static InitialSpend,
    construction: &'static AllocationConstruction,
    authority: &'static CellConstruction,
    image: Option<&[u8]>,
) -> (CellId, AllocationId) {
    let length = physical.length().get();
    assert!(length.is_power_of_two());
    let mut spending = None;
    let mut closing = None;
    unsafe {
        space.publish_initial(
            allowance,
            ByteLength::new(length),
            Alignment::new(length).unwrap(),
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let request = Request::new(
        ByteLength::new(length),
        Alignment::new(length).unwrap(),
        physical,
        None,
        RamPurpose::Cell,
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
            Search::NoRange => panic!("original ordinary page is available"),
        }
    };
    assert_eq!(candidate.physical(), physical);
    let allocation = spending.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(spending.issue(construction, Fast), Ok(allocation));
    let mut material = None;
    unsafe { construction.take(&mut material) }.unwrap();
    let material = unsafe { MappedStorage::prepare(material.take().unwrap(), mapped(physical)) }
        .ok()
        .unwrap();
    let cell = match image {
        Some(image) => {
            let (material, error) = authority
                .publish(slot, spending, material, Fast)
                .err()
                .unwrap();
            assert_eq!(error, cell::Error::Scope);
            authority.publish_image(slot, spending, material, image, Fast)
        }
        None => authority.publish(slot, spending, material, Fast),
    }
    .ok()
    .unwrap();
    closing.unwrap().revoke().unwrap();
    spending.release().unwrap();
    (cell, allocation)
}
