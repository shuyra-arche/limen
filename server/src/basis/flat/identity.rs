use super::Generation;

/// Exact logical space identity at one generation of its resident slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlatId {
    pub(super) slot: usize,
    pub(super) generation: Generation,
}

impl PartialOrd for FlatId {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        (self.slot == other.slot).then(|| self.generation.cmp(&other.generation))
    }
}
