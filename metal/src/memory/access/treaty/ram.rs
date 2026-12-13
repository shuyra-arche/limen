//! Exclusive storage through an already established CPU address relationship.

use core::{marker::PhantomData, mem::MaybeUninit, ptr::NonNull, slice};

use crate::model::ByteRange;
use crate::model::{ByteLength, PhysicalAddress, PhysicalRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Range,
    Split,
}

/// An exclusive byte borrow, not a physical allocation or a translation
/// authority. The original CPU address relationship (Bare, fixed or translated)
/// and backing storage must remain valid through every derived use.
#[must_use]
pub struct MappedRange<'a> {
    physical: PhysicalRange,
    bytes: &'a mut [MaybeUninit<u8>],
}

/// The original storage with its exclusive byte reference ended.
/// Its owner preserves the actual address relationship and backing RAM while
/// hardware may access the bytes.
#[must_use]
pub struct RetainedRange<'a> {
    physical: PhysicalRange,
    origin: RetainedOrigin,
    lifetime: PhantomData<&'a mut [MaybeUninit<u8>]>,
}

/// The single borrow that originally covered all its retained subranges.
/// Carrying this pointer does not grant access outside the owned subrange.
#[derive(Clone, Copy)]
struct RetainedOrigin {
    start: PhysicalAddress,
    bytes: NonNull<[MaybeUninit<u8>]>,
}

/// Geometry and provenance for preflight. This snapshot carries no access
/// right. A successful check applies only to the retained inputs that remain
/// protected through the matching commit.
#[derive(Clone, Copy)]
pub struct RetainedSnapshot {
    physical: PhysicalRange,
    origin: RetainedOrigin,
}

impl RetainedSnapshot {
    pub fn physical(self) -> PhysicalRange {
        self.physical
    }

    /// Extend an ordered prefix by an adjacent part from the same complete
    /// retained borrow. Neither a numeric adjacency nor another borrow of
    /// adjacent physical bytes establishes a shared origin.
    pub fn append(self, right: Self) -> Option<Self> {
        if self.origin.start != right.origin.start
            || !core::ptr::eq(self.origin.bytes.as_ptr(), right.origin.bytes.as_ptr())
            || self.physical.end() != right.physical.start()
        {
            return None;
        }
        let physical = PhysicalRange::new(self.physical.start(), right.physical.end())?;
        Some(Self { physical, ..self })
    }
}

/// One checked byte span of retained storage. The caller must keep its
/// original retention and exclusive access claim until this span is consumed.
pub struct RetainedBytes {
    bytes: NonNull<[MaybeUninit<u8>]>,
}

impl RetainedBytes {
    /// This profile supports a real RV64 Bare byte through its identity-mapped
    /// original borrow. A retained physical allocation alone is insufficient.
    pub fn is_bare_range(&self, physical: PhysicalRange) -> bool {
        #[cfg(limen_handoff = "sbi")]
        {
            use crate::memory::mmu::internal::riscv64::context::Context;
            physical.length().as_usize() == Some(self.bytes.len())
                && self.bytes.cast::<u8>().as_ptr().addr() as u64 == physical.start().get()
                && Context::current() == Some(Context::BARE)
        }
        #[cfg(not(limen_handoff = "sbi"))]
        {
            let _ = physical;
            false
        }
    }

    /// Read the initialized byte under its original exclusive claim.
    pub unsafe fn read_byte(self) -> u8 {
        assert_eq!(self.bytes.len(), 1);
        unsafe { self.bytes.cast::<u8>().as_ptr().read_volatile() }
    }

    /// Write the byte under its original exclusive claim.
    pub unsafe fn write_byte(self, value: u8) {
        assert_eq!(self.bytes.len(), 1);
        unsafe { self.bytes.cast::<u8>().as_ptr().write_volatile(value) }
    }

    /// # Safety
    /// The initialized original bytes must be retained without a conflicting
    /// writer through the copy. The output is an independent Rust borrow.
    pub unsafe fn read_into(self, output: &mut [u8]) {
        assert_eq!(self.bytes.len(), output.len());
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.bytes.as_ptr().cast::<u8>(),
                output.as_mut_ptr(),
                output.len(),
            );
        }
    }

    /// # Safety
    /// The original address relationship is retained and every conflicting access
    /// is excluded.
    pub unsafe fn clear(self) {
        unsafe {
            self.bytes
                .as_ptr()
                .cast::<u8>()
                .write_bytes(0, self.bytes.len())
        };
    }

    /// # Safety
    /// Both original address relationships are retained, all conflicting access
    /// is excluded and the two spans cannot overlap.
    pub unsafe fn copy_to(self, destination: Self) {
        assert_eq!(self.bytes.len(), destination.bytes.len());
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.bytes.as_ptr().cast::<MaybeUninit<u8>>(),
                destination.bytes.as_ptr().cast::<MaybeUninit<u8>>(),
                self.bytes.len(),
            )
        };
    }
}

// Moving this unique retention does not access the bytes or change their
// CPU address. The original owner retains every hardware duty.
unsafe impl Send for RetainedRange<'_> {}

impl<'a> RetainedRange<'a> {
    pub fn physical(&self) -> PhysicalRange {
        self.physical
    }

    pub fn bytes(&self) -> NonNull<[MaybeUninit<u8>]> {
        let offset = usize::try_from(self.physical.start().get() - self.origin.start.get())
            .expect("retained offset fits the original borrow");
        let length = self
            .physical
            .length()
            .as_usize()
            .expect("original retained length");
        // Every view stays within the original borrow, and address arithmetic
        // starts at its retained pointer rather than a reconstructed address.
        let bytes = unsafe { self.origin.bytes.cast::<MaybeUninit<u8>>().add(offset) };
        NonNull::slice_from_raw_parts(bytes, length)
    }

    /// Check that the supplied parts exactly partition this original range
    /// in increasing order, with no overlap, gap, or omitted endpoint.
    pub fn partitions<const PARTS: usize>(&self, parts: &[PhysicalRange; PARTS]) -> bool {
        if PARTS < 2 {
            return false;
        }
        let mut next = self.physical.start();
        for part in parts {
            if part.start() != next || part.end() > self.physical.end() {
                return false;
            }
            next = part.end();
        }
        next == self.physical.end()
    }

    /// Repartition the one unique retained borrow without introducing any
    /// new address relationship or byte access. Failure returns the unchanged owner.
    pub fn split_many<const PARTS: usize>(
        self,
        parts: [PhysicalRange; PARTS],
    ) -> Result<[Self; PARTS], (Self, Error)> {
        if !self.partitions(&parts) {
            return Err((self, Error::Split));
        }
        Ok(parts.map(|physical| Self {
            physical,
            origin: self.origin,
            lifetime: PhantomData,
        }))
    }

    pub fn snapshot(&self) -> RetainedSnapshot {
        RetainedSnapshot {
            physical: self.physical,
            origin: self.origin,
        }
    }

    /// Preflight the forward union of retained pieces from one original
    /// borrow. Independently borrowed adjacent ranges do not qualify.
    pub fn merged_range(&self, right: &Self) -> Option<PhysicalRange> {
        // The constructor received an exclusive borrow of the whole extent.
        // Distinct live origins cannot represent the same complete slice.
        // Subdivision copies this pointer and its metadata without creating
        // a second borrow, and keeps only disjoint subranges accessible.
        self.snapshot()
            .append(right.snapshot())
            .map(RetainedSnapshot::physical)
    }

    /// Regroup two original adjacent pieces, keeping both inputs unchanged
    /// on rejection. The union retains the full original borrow provenance.
    pub fn merge(self, right: Self) -> Result<Self, (Self, Self, Error)> {
        let Some(physical) = self.merged_range(&right) else {
            return Err((self, right, Error::Range));
        };
        Ok(Self { physical, ..self })
    }

    /// Locate a checked byte span without borrowing the underlying bytes.
    pub fn bytes_in(&self, range: ByteRange) -> Option<RetainedBytes> {
        let start = usize::try_from(range.start().get()).ok()?;
        let length = range.length().as_usize()?;
        let bytes = self.bytes();
        if start.checked_add(length)? > bytes.len() {
            return None;
        }
        // The checked extent is within the original non-null byte slice.
        let bytes = unsafe { bytes.cast::<MaybeUninit<u8>>().add(start) };
        Some(RetainedBytes {
            bytes: NonNull::slice_from_raw_parts(bytes, length),
        })
    }

    /// Recover exclusive access through the original pointer and address relationship.
    ///
    /// # Safety
    /// The original owner must have retired or excluded all hardware and
    /// conflicting software access to the entire range. The backing storage
    /// must still be valid at its original CPU address with compatible
    /// attributes and remain exclusively borrowed through the returned use.
    pub unsafe fn into_exclusive(self) -> MappedRange<'a> {
        MappedRange {
            physical: self.physical(),
            bytes: unsafe { self.bytes().as_mut() },
        }
    }
}

impl<'a> MappedRange<'a> {
    /// Publish initialized executable bytes with the original mapping retained.
    pub fn publish_image(&mut self) {
        #[cfg(target_arch = "aarch64")]
        {
            unsafe extern "Rust" {
                safe static LIMEN_CACHE_PUBLICATION: crate::memory::cache::PublicationSet;
            }
            let bytes = self.bytes();
            unsafe { LIMEN_CACHE_PUBLICATION.instructions(bytes.as_ptr().cast(), bytes.len()) };
        }
    }

    /// # Safety
    /// The caller is the actual storage owner or its authorized borrower.
    /// If the geometric check succeeds, the entire slice must be ordinary
    /// writable RAM, with each byte
    /// corresponding to the supplied physical byte in order. The storage
    /// must satisfy Rust slice validity and exclusivity, including through
    /// every alias and any hardware access. Preserve the actual CPU address
    /// relationship, compatible attributes and the backing material until
    /// all derived borrows and typed objects have ended. A numeric address or a
    /// successfully checked physical extent does not establish these facts.
    pub unsafe fn new(
        physical: PhysicalRange,
        bytes: &'a mut [MaybeUninit<u8>],
    ) -> Result<Self, Error> {
        if physical.length().as_usize() != Some(bytes.len()) {
            return Err(Error::Range);
        }
        Ok(Self { physical, bytes })
    }

    /// Borrow RAM through an established equal-address CPU relationship.
    /// Bare and identity translation both qualify when the caller establishes
    /// their actual conditions. Reject invalid geometry before forming a reference
    /// and retain the supplied pointer's provenance.
    ///
    /// # Safety
    /// On success, `base` must provide a single valid ordinary RAM storage range
    /// covering the complete physical extent. The actual owner must keep its
    /// actual writable address relationship and compatible attributes live, and
    /// exclude conflicting software or hardware access for `'a`. A matching
    /// address does not prove Bare mode, a translation, or any of these conditions.
    pub unsafe fn from_identity(
        physical: PhysicalRange,
        base: NonNull<MaybeUninit<u8>>,
    ) -> Result<Self, Error> {
        let start = usize::try_from(physical.start().get()).map_err(|_| Error::Range)?;
        let end = usize::try_from(physical.end().get()).map_err(|_| Error::Range)?;
        let length = end.checked_sub(start).ok_or(Error::Range)?;
        if length == 0 || length > isize::MAX as usize || base.addr().get() != start {
            return Err(Error::Range);
        }
        let bytes = unsafe { slice::from_raw_parts_mut(base.as_ptr(), length) };
        Ok(Self { physical, bytes })
    }

    pub fn physical(&self) -> PhysicalRange {
        self.physical
    }

    pub fn length(&self) -> usize {
        self.bytes.len()
    }

    pub fn bytes(&mut self) -> &mut [MaybeUninit<u8>] {
        self.bytes
    }

    pub fn address(&self) -> usize {
        self.bytes.as_ptr().addr()
    }

    pub fn into_bytes(self) -> &'a mut [MaybeUninit<u8>] {
        self.bytes
    }

    /// End the ordinary exclusive reference while retaining the original
    /// address relationship, storage and pointer provenance for its owner.
    pub fn into_retained(self) -> RetainedRange<'a> {
        RetainedRange {
            physical: self.physical,
            origin: RetainedOrigin {
                start: self.physical.start(),
                bytes: NonNull::from_mut(self.bytes),
            },
            lifetime: PhantomData,
        }
    }

    /// Consume one exclusive borrow and derive two disjoint borrows. This
    /// does not divide the source Plot or create independent refund
    /// rights. Invalid offsets return the unchanged original borrow.
    pub fn split(self, offset: ByteLength) -> Result<(Self, Self), (Self, Error)> {
        let Some((left, right)) = self
            .physical
            .start()
            .advance(offset)
            .and_then(|mid| self.physical.split(mid))
        else {
            return Err((self, Error::Split));
        };
        let offset = offset.as_usize().expect("offset within the original slice");
        let (prefix, suffix) = self.bytes.split_at_mut(offset);
        Ok((
            Self {
                physical: left,
                bytes: prefix,
            },
            Self {
                physical: right,
                bytes: suffix,
            },
        ))
    }
}

/// Order coherent Normal CPU RAM accesses across an original ownership
/// boundary. Call outside ordinary Turns. This is only a memory-ordering
/// operation: the actual owners must independently exclude old accesses,
/// and noncoherent memory or device users require their own completion.
pub fn synchronize_coherent() {
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
#[path = "../../../../tests/memory/access/ram.rs"]
mod tests;
