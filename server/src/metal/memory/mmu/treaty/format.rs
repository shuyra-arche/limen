//! Structural operations needed by an owned tree independently of its material.

use core::mem::MaybeUninit;
use core::ptr::NonNull;
use limen_treaty::model::{ByteLength, PhysicalAddress};

pub struct TableLayout {
    pub bytes: ByteLength,
    pub alignment: usize,
    pub entries: usize,
}

/// The real geometry and structural entry rules for one admitted backend.
///
/// # Safety
/// Layout, initialization and access must agree at each supported level.
/// Entry access must stay in the supplied original material. A live read must
/// use the backend's actual hardware-compatible width and memory semantics.
pub unsafe trait TableFormat: Copy + Eq + 'static {
    type Entry: Copy + Eq;
    type PrivateEntry: ?Sized;
    /// Structural exclusion retained with the original root, if any.
    type RootBorrow: Copy + Eq;
    type Claims;

    fn layout(self, level: usize) -> Option<TableLayout>;
    fn addresses_table(self, level: usize, address: PhysicalAddress) -> bool;
    fn claims(self, level: usize) -> Self::Claims;
    fn claimed(self, claims: &Self::Claims, index: usize) -> bool;
    fn borrowed(self, root: Self::RootBorrow, index: usize) -> bool;
    fn initialize(self, level: usize, bytes: &mut [MaybeUninit<u8>]) -> bool;
    fn private_entry(
        self,
        level: usize,
        bytes: &mut [MaybeUninit<u8>],
        index: usize,
    ) -> Option<&mut Self::PrivateEntry>;

    /// # Safety
    /// The original private entry was initialized by this format.
    unsafe fn read_private(entry: &Self::PrivateEntry) -> Self::Entry;
    fn write_private(entry: &mut Self::PrivateEntry, value: Self::Entry);

    /// Publish a private descriptor using the visibility of the admitted format.
    fn publish_private(self, entry: &mut Self::PrivateEntry, value: Self::Entry) {
        Self::write_private(entry, value);
    }

    /// # Safety
    /// The material keeps the original aligned live mapping retained and
    /// the caller excludes software edits for the duration of this read.
    #[cfg(limen_target)]
    unsafe fn read_live(
        self,
        level: usize,
        bytes: NonNull<[MaybeUninit<u8>]>,
        index: usize,
    ) -> Option<Self::Entry>;

    /// Portable formats can participate in private table construction without
    /// implementing live descriptor reads. A tree walk rejects a missing read.
    ///
    /// # Safety
    /// The original material and software exclusion must cover this read.
    #[cfg(not(limen_target))]
    unsafe fn read_live(
        self,
        _level: usize,
        _bytes: NonNull<[MaybeUninit<u8>]>,
        _index: usize,
    ) -> Option<Self::Entry> {
        None
    }

    fn empty(self, level: usize) -> Self::Entry;
    fn branch(self, level: usize, address: PhysicalAddress) -> Option<Self::Entry>;
    fn matches_branch(self, level: usize, address: PhysicalAddress, entry: Self::Entry) -> bool;
}
