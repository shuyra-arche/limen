//! Physical access identities and phases.
use super::super::{CellId, Key, pend};

/// Identifies one registered use in an exact Cell instance, not a permit
/// or the identity of the owner that consumes the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UseId(pub(in crate::basis::cell) Key<CellId>);

// A retention boundary can already name the original Cell (a Care
// round or the current access of a View). Keep the complete local key
// only after checking that exact instance, including its generation.
impl CellId {
    pub(in crate::basis) fn position(self, access: UseId) -> Option<Key<()>> {
        (access.cell() == self).then_some(access.0.local())
    }

    pub(in crate::basis) fn access(self, position: Key<()>) -> UseId {
        UseId(position.in_scope(self))
    }
}

impl UseId {
    pub(crate) fn cell(self) -> CellId {
        self.0.scope()
    }

    pub(crate) fn consumer<T: 'static>(self) -> UseConsumer {
        let cell = self.cell();
        UseConsumer::new::<T>(
            cell.slot,
            cell.generation,
            self.0.slot(),
            self.0.generation(),
        )
    }
}

/// Exact generational location of the original consumer's accepted effect.
/// The consumer and the Pend registration name the same target. The
/// owner's type, scope and both generations are checked on recovery.
pub type UseConsumer = pend::UseTarget;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis::cell) enum UsePhase {
    Issued,
    Adopted,
}
