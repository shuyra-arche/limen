//! Exclusive actual storage for one ordinary issued Allocation.

use core::mem::MaybeUninit;

use crate::metal::memory::access::treaty::ram::MappedRange;
use limen_treaty::model::PhysicalRange;

use super::super::allowance::permit::{AllocationPermit, InitialAccess};
use super::super::{Allocation, AllocationId, Error};

/// The unique original Allocation paired with its exact exclusive RAM access.
/// Neither a physical address nor a same-length slice can substitute for
/// the original material and actual CPU address relationship.
#[must_use]
pub struct MappedStorage<'a> {
    allocation: Allocation,
    mapping: MappedRange<'a>,
}

impl<'a> MappedStorage<'a> {
    /// # Safety
    /// Both inputs must be valid independently. If their ranges match, the
    /// caller must establish that the borrow belongs to this exact issued
    /// Allocation, not a different generation at the same address. The
    /// original owner must preserve the address relationship and exclusive-storage
    /// obligations through all derived uses and their settlement. Range
    /// equality proves geometry only, not identity or hardware lifetime.
    pub unsafe fn prepare(
        allocation: Allocation,
        mapping: MappedRange<'a>,
    ) -> Result<Self, (Allocation, MappedRange<'a>, Error)> {
        if allocation.physical() != mapping.physical() {
            return Err((allocation, mapping, Error::Range));
        }
        Ok(Self {
            allocation,
            mapping,
        })
    }

    pub fn id(&self) -> AllocationId {
        self.allocation.id()
    }

    pub fn physical(&self) -> PhysicalRange {
        self.mapping.physical()
    }

    pub(crate) fn initial_access(&self, permit: AllocationPermit) -> Result<InitialAccess, Error> {
        self.allocation.access_from(permit)
    }

    /// Initialize all private bytes before first ordinary Cell publication.
    pub(crate) fn clear(&mut self) {
        self.mapping.bytes().fill(MaybeUninit::new(0));
    }

    /// Initialize exclusive image storage before publishing any byte access.
    pub(crate) fn initialize_image(&mut self, image: &[u8]) -> Result<(), Error> {
        self.initialize_data(image)?;
        #[cfg(all(limen_target, target_arch = "aarch64"))]
        crate::metal::memory::access::aarch64::publish_image(self.mapping.bytes());
        Ok(())
    }

    pub(crate) fn initialize_data(&mut self, image: &[u8]) -> Result<(), Error> {
        let bytes = self.mapping.bytes();
        if image.is_empty() || image.len() > bytes.len() {
            return Err(Error::Range);
        }
        let (text, padding) = bytes.split_at_mut(image.len());
        text.write_copy_of_slice(image);
        padding.fill(MaybeUninit::new(0));
        Ok(())
    }

    pub(crate) fn mapped_address(&self) -> usize {
        self.mapping.address()
    }

    /// Recover the two original inputs from a private preparation. This
    /// does not retire the address relationship, the Allocation, or any hardware effect.
    pub fn into_parts(self) -> (Allocation, MappedRange<'a>) {
        (self.allocation, self.mapping)
    }

    pub(in crate::metal::memory::allocator) fn allocation(&self) -> &Allocation {
        &self.allocation
    }

    pub(in crate::metal::memory::allocator) fn mapping(&self) -> &MappedRange<'a> {
        &self.mapping
    }

    pub(in crate::metal::memory::allocator) fn mapping_mut(&mut self) -> &mut MappedRange<'a> {
        &mut self.mapping
    }
}
