//! Co-located leaf storage with no child or persistent-use index.

use crate::metal::identity::treaty::Generation;

use super::{Admission, Error, Pend};

/// The shared gate and ledger for a compact, resident single holding.
/// The original resource owner serializes changes to both in its Turn.
pub(crate) struct LeafAuthorization<Permit> {
    pend: Pend<Permit>,
    admission: Admission,
}

impl<Permit: Copy> LeafAuthorization<Permit> {
    pub(crate) fn held(permit: Permit) -> Self {
        Self {
            pend: Pend::held(permit),
            admission: Admission::Open,
        }
    }

    pub(super) fn is_held(&self) -> bool {
        self.pend.is_held()
    }

    pub(crate) fn resolve(&self) -> Result<Permit, Error> {
        let permit = self.pend.resolve()?;
        self.admission.check_open()?;
        Ok(permit)
    }

    pub(crate) fn consume(&mut self) -> Result<Permit, Error> {
        self.pend.consume()
    }

    pub(crate) fn shut(&mut self) {
        self.admission = Admission::Shut;
    }

    pub(in crate::basis) fn is_shut(&self) -> bool {
        self.admission.check_open() == Err(Error::Revoked)
    }
}

/// The authorization record supplied by a compact leaf owner. Its generation
/// advances on publication, independently of consent and receipt generations.
/// The owner keeps the backing storage and protects it with its existing Turn.
pub(super) struct LeafSlot<Permit> {
    generation: Option<Generation>,
    pub(super) record: Option<LeafAuthorization<Permit>>,
}

impl<Permit> LeafSlot<Permit> {
    pub(super) const EMPTY: Self = Self {
        generation: None,
        record: None,
    };

    #[cfg(test)]
    pub(super) fn generation(&self) -> Option<Generation> {
        self.generation
    }

    pub(super) fn get(&self, generation: Generation) -> Result<&LeafAuthorization<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.record.as_ref().ok_or(Error::Receiver)
    }

    pub(super) fn get_mut(
        &mut self,
        generation: Generation,
    ) -> Result<&mut LeafAuthorization<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.record.as_mut().ok_or(Error::Receiver)
    }
}

impl<Permit: Copy> LeafSlot<Permit> {
    pub(super) fn next_publication(&self) -> Result<Generation, Error> {
        if self.record.as_ref().is_some_and(LeafAuthorization::is_held) {
            return Err(Error::Installed);
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }

    pub(super) fn publish(&mut self, generation: Generation, permit: Permit) {
        assert_eq!(self.next_publication(), Ok(generation));
        self.generation = Some(generation);
        self.record = Some(LeafAuthorization::held(permit));
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn reclaim(&mut self, generation: Generation) -> Result<(), Error> {
        if self.get(generation)?.is_held() {
            return Err(Error::Receiver);
        }
        self.record = None;
        Ok(())
    }
}
