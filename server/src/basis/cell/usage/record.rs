//! Physical access identities and phases.
use super::super::{CellId, Key, pend};

/// Identifies one registered use in an exact Cell instance, not a permit
/// or the identity of the owner that consumes the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UseId(pub(in crate::basis::cell) Key<CellId>);

impl UseId {
    pub(crate) fn cell(self) -> CellId {
        self.0.scope()
    }

    pub(crate) fn consumer<T: 'static>(self) -> UseConsumer {
        let cell = self.cell();
        UseConsumer(pend::UseTarget::new::<T>(
            cell.slot,
            cell.generation,
            self.0.slot(),
            self.0.generation(),
        ))
    }
}

/// Exact generational location of the original consumer's accepted effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UseConsumer(pub(crate) pend::UseTarget);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis::cell) enum UsePhase {
    Issued,
    Adopted,
}
