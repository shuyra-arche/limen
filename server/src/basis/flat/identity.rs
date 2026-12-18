use super::{FlatStorage, Generation};
use crate::utils::identity::treaty::Location;
use core::{fmt, ptr};

/// Flat issues the same opaque key for a logical space and for each
/// prepaid request type. Only this owner can construct one. A key does
/// not retain a reader or establish that its generation is still live.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Id<T>(T);

impl<S> Id<Location<S>> {
    pub(super) fn at(storage: &'static S, generation: Generation) -> Self {
        Self(Location {
            storage,
            generation,
        })
    }
    pub(super) fn storage(self) -> &'static S {
        self.0.storage
    }
    pub(super) fn generation(self) -> Generation {
        self.0.generation
    }
}

/// Exact logical space at its original permanent position.
pub type FlatId = Id<Location<FlatStorage>>;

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
