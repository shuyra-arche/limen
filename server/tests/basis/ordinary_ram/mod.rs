//! Publish an exact ordinary Cell from a guest's retained RAM allocation.
use limen_server::{
    basis::{
        cage::{CageOwner, ObjectSlot, Published},
        cell::{self, CellId, CellObject, CellOrigin, CellReturn, CellSlot},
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

/// Allocate the original ordinary RAM and publish its unique disposition in
/// the supplied Cage. The fixture receives no implicit byte grant.
#[inline(never)]
pub(crate) unsafe fn publish_shared(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellSlot,
    spending: &'static InitialSpend,
    construction: &'static AllocationConstruction,
    home: &CageOwner,
    position: &'static ObjectSlot<CellObject>,
    returning: &'static CellReturn,
    image: Option<&[u8]>,
) -> (Published<CellObject>, CellId, AllocationId) {
    let (material, spending, closing) =
        unsafe { allocation::allocate(allowance, physical, mapped, spending, construction) };
    let allocation = material.id();
    let private = match image {
        Some(image) => {
            let (material, error) = slot.create_private(spending, material, Fast).err().unwrap();
            assert_eq!(error, cell::Error::Scope);
            slot.create_private_image(spending, material, image, Fast)
        }
        None => slot.create_private(spending, material, Fast),
    }
    .ok()
    .unwrap();
    let cell = private.id();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let object = private
        .publish_in(home.directory(), position, returning, Fast)
        .ok()
        .unwrap();
    (object, cell, allocation)
}
