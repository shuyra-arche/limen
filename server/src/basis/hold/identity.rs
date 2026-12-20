use super::{FlatStorage, Generation};
use crate::utils::identity::treaty::{Key, Location};
use core::{fmt, ptr};

/// Only Flat can name its original space, request or content position.
/// No identity retains a reader or establishes that the position is live.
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

// Keep the decision role when the enclosing Slot or recovery result
// supplies the namespace. A bare Slot key is not a content declaration.
impl<S: fmt::Debug> fmt::Debug for Id<Key<S>> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DecisionId").field(&self.0).finish()
    }
}

impl Id<Key<FlatId>> {
    pub(super) fn issued(key: Key<FlatId>) -> Self {
        Self(key)
    }
    pub(super) fn key(self) -> Key<FlatId> {
        self.0
    }
    pub(super) fn local(self) -> Id<Key<()>> {
        Id(self.0.local())
    }
}

impl Id<Key<()>> {
    pub(super) fn in_scope(self, flat: FlatId) -> Id<Key<FlatId>> {
        Id(self.0.in_scope(flat))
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
