//! Obtain the real mapped allocation and its exact spending authority.
use metal::model::{Alignment, ByteLength, PhysicalRange};
use {
    limen_server::{
        basis::pend::initial::{Handle, Initial as InitialPend, InitialSpend, Revoker},
        utils::{
            allocator::treaty::{
                AllocationConstruction, Allowance, LookupObservation, MappedStorage, RamPurpose,
                Request, Search,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};

#[inline(never)]
pub(crate) unsafe fn allocate(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    space: &'static InitialSpend,
    construction: &'static AllocationConstruction,
) -> (MappedStorage<'static>, Handle, Revoker) {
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
    (material, spending, closing.unwrap())
}
