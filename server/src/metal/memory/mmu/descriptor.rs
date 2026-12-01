//! Aligned 64-bit little-endian descriptors in the admitted 4 KiB formats.

use core::mem::{MaybeUninit, size_of};
#[cfg(limen_cooperative)]
use core::{mem::align_of, ptr::NonNull};

pub(crate) const TABLE_ENTRIES: usize = 512;
pub(crate) const PAGE_SHIFT: u32 = 12;
pub(crate) const PAGE_BYTES: u64 = 1 << PAGE_SHIFT;
#[cfg(limen_cooperative)]
pub(crate) const LEVEL_BITS: u32 = TABLE_ENTRIES.ilog2();

pub(crate) type Descriptor = [MaybeUninit<u8>; size_of::<u64>()];

pub(crate) fn entries(bytes: &mut [MaybeUninit<u8>]) -> Option<&mut [Descriptor]> {
    let (entries, rest) = bytes.as_chunks_mut();
    (entries.len() == TABLE_ENTRIES && rest.is_empty()).then_some(entries)
}

/// # Safety
/// The private table owner has initialized this exact descriptor.
pub(crate) unsafe fn decode(entry: &Descriptor) -> u64 {
    u64::from_le_bytes(entry.map(|byte| unsafe { byte.assume_init() }))
}

pub(crate) fn encode(entry: &mut Descriptor, value: u64) {
    *entry = value.to_le_bytes().map(MaybeUninit::new);
}

/// An aligned native descriptor in the original retained table. This
/// observation carries no right to edit or retire the table.
#[cfg(limen_cooperative)]
#[derive(Clone, Copy)]
pub(crate) struct LiveEntry(NonNull<u64>);

#[cfg(limen_cooperative)]
impl LiveEntry {
    pub(crate) fn locate(bytes: NonNull<[MaybeUninit<u8>]>, index: usize) -> Option<Self> {
        if bytes.len() != PAGE_BYTES as usize || index >= TABLE_ENTRIES {
            return None;
        }
        let word = bytes
            .as_ptr()
            .cast::<u8>()
            .wrapping_add(index * size_of::<u64>());
        if !word.addr().is_multiple_of(align_of::<u64>()) {
            return None;
        }
        NonNull::new(word.cast()).map(Self)
    }

    pub(crate) fn address(self) -> *const u8 {
        self.0.as_ptr().cast()
    }

    /// # Safety
    /// Preserve the original retained mapping and exclude software writers.
    /// The native walker may update the admitted hardware-managed bits.
    pub(crate) unsafe fn read(self) -> u64 {
        u64::from_le(unsafe { self.0.as_ptr().read_volatile() })
    }

    /// # Safety
    /// This operation must publish an empty entry or break an exact
    /// retiring entry. The caller owns the corresponding MMU effect and
    /// has excluded software writers. Do not use it for in-place flag edits.
    pub(crate) unsafe fn write(self, value: u64) {
        unsafe { self.0.as_ptr().write_volatile(value.to_le()) };
    }
}
