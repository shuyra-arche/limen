//! Actual ordinary RAM publication for native shared physical access tests.
use metal::model::PhysicalRange;
use {
    limen_server::{
        basis::{
            cage::{CageOwner, ObjectSlot, Published},
            cell::CellId,
            material::{self, CellObject, CellReturn, CellStorage},
            pend::initial::InitialSpend,
        },
        utils::{
            allocator::treaty::{AllocationConstruction, AllocationId, Allowance},
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};

#[path = "allocation.rs"]
pub(crate) mod allocation;

/// Allocate the original ordinary RAM and publish its unique disposition in
/// the supplied Cage. The fixture receives no implicit byte grant.
#[inline(never)]
pub(crate) unsafe fn publish_shared(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellStorage,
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
            assert_eq!(error, material::Error::Scope);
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
