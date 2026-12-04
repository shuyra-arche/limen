use super::{ByteRange, Generation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellId {
    pub(super) slot: usize,
    pub(super) generation: Generation,
}

/// A byte interval in an exact Cell generation. This value identifies a
/// target; physical access still requires a live grant and an accepted use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellRegion {
    pub cell: CellId,
    pub bytes: ByteRange,
}
