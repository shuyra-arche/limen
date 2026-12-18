use super::FlatStorage;
use crate::utils::identity::treaty::Location;
use core::{fmt, ptr};

/// Exact logical space identity at one generation of its resident slot.
/// The position is stable before the first issue. It grants no use of
/// the instance, which must be revalidated under its original Turn.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct FlatId(pub(super) Location<FlatStorage>);

impl FlatId {
    pub(super) fn storage(self) -> &'static FlatStorage {
        self.0.storage
    }
}

impl fmt::Debug for FlatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlatId")
            .field("slot", &ptr::from_ref(self.storage()).addr())
            .field("generation", &self.0.generation)
            .finish()
    }
}

impl PartialOrd for FlatId {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        ptr::eq(self.storage(), other.storage()).then(|| self.0.generation.cmp(&other.0.generation))
    }
}
