//! Identities shared by logical holdings and physical maintenance records.

use limen_treaty::model::PageOffset;

use crate::metal::identity::treaty::{Generation, Key};

/// Exact logical space identity at one generation of its resident slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlatId {
    pub(super) slot: usize,
    pub(super) generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingId(pub(super) Key<FlatId>, pub(super) Generation);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldAt {
    pub flat: FlatId,
    pub start: PageOffset,
    pub holding: HoldingId,
}
