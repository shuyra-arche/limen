//! Publish an exact ordinary Cell from a guest's retained RAM allocation.
use limen_server::{
    basis::{
        cell::{self, CellId, CellOrigin, CellSlot},
        pend::initial::InitialSpend,
    },
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{AllocationConstruction, AllocationId, Allowance},
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::PhysicalRange;
pub(super) mod allocation;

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
    authority: &'static CellOrigin,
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
    authority: &'static CellOrigin,
    image: Option<&[u8]>,
) -> (CellId, AllocationId) {
    let (material, spending, closing) =
        unsafe { allocation::allocate(allowance, physical, mapped, space, construction) };
    let allocation = material.id();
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
    closing.revoke().unwrap();
    spending.release().unwrap();
    (cell, allocation)
}
