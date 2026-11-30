//! Private descriptor layout for the admitted 4 KiB CPU table formats.

use core::mem::{MaybeUninit, size_of};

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
