//! Physical access identities, phases and general access records.
use super::super::{ByteRange, CellId, Error, Key, Rights, Use, pend};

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

#[derive(Debug)]
pub(in crate::basis::cell) struct UseRecord<S> {
    pub(in crate::basis::cell) id: UseId,
    pub(in crate::basis::cell) range: ByteRange,
    pub(in crate::basis::cell) rights: Rights,
    pub(in crate::basis::cell) state: S,
}

impl<S> UseRecord<S> {
    pub(in crate::basis::cell) fn prepare(
        id: UseId,
        range: ByteRange,
        rights: Rights,
        state: S,
    ) -> (Self, Use) {
        (
            Self {
                id,
                range,
                rights,
                state,
            },
            Use { id },
        )
    }

    pub(in crate::basis::cell) fn check(&self, access: &Use) -> Result<(), Error> {
        if access.id != self.id {
            return Err(Error::Scope);
        }
        Ok(())
    }
}
