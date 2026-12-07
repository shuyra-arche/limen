//! The exact Deck record and its local gate.
use super::{CustodyPosition, DeckId, DeckObservation, Error, Phase, Slot};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeckLifecycle {
    Living,
    Closing,
    Draining,
}

pub(super) struct DeckGate {
    lifecycle: DeckLifecycle,
    // These are different responsibilities. A rollback only clears a
    // preparation; Unit Ended clears the published Seat.
    pub(super) prepared: usize,
    pub(super) published: usize,
}

impl DeckGate {
    pub(super) const fn new() -> Self {
        Self {
            lifecycle: DeckLifecycle::Living,
            prepared: 0,
            published: 0,
        }
    }

    pub(super) fn phase(&self) -> Phase {
        match self.lifecycle {
            DeckLifecycle::Living => Phase::Living,
            DeckLifecycle::Closing => Phase::Closing,
            DeckLifecycle::Draining => Phase::Draining,
        }
    }

    pub(super) fn close(&mut self) {
        if self.lifecycle == DeckLifecycle::Living {
            self.lifecycle = DeckLifecycle::Closing;
        }
    }

    pub(super) fn begin_drain(&mut self) -> Result<Phase, Error> {
        match self.lifecycle {
            DeckLifecycle::Living => Err(Error::State),
            DeckLifecycle::Closing if self.prepared != 0 || self.published != 0 => {
                Ok(Phase::Closing)
            }
            DeckLifecycle::Closing | DeckLifecycle::Draining => {
                debug_assert_eq!((self.prepared, self.published), (0, 0));
                self.lifecycle = DeckLifecycle::Draining;
                Ok(Phase::Draining)
            }
        }
    }

    pub(super) fn check_draining(&self) -> Result<(), Error> {
        match self.lifecycle {
            DeckLifecycle::Living => Err(Error::State),
            DeckLifecycle::Closing => Err(Error::Busy),
            DeckLifecycle::Draining => Ok(()),
        }
    }

    pub(super) fn prepare(&mut self) {
        assert_eq!(self.lifecycle, DeckLifecycle::Living, "new Seat admission");
        self.prepared += 1;
    }

    pub(super) fn publish(&mut self) {
        assert_eq!(
            self.lifecycle,
            DeckLifecycle::Living,
            "original Seat admission"
        );
        self.cancel();
        self.published += 1;
    }

    pub(super) fn cancel(&mut self) {
        self.prepared = self
            .prepared
            .checked_sub(1)
            .expect("original prepared Seat");
    }

    pub(super) fn consume(&mut self) {
        self.published = self
            .published
            .checked_sub(1)
            .expect("original published Seat");
    }
}

pub(super) struct DeckRecord {
    pub(super) custody: Option<Slot>,
    pub(super) gate: DeckGate,
    pub(super) associations: usize,
    pub(super) association_head: Option<Slot>,
    pub(super) projections: usize,
    pub(super) projection_head: Option<crate::basis::nest::ViewId>,
}

impl DeckRecord {
    pub(super) fn check_edges_settled(&self) -> Result<(), Error> {
        if self.projections != 0
            || self.projection_head.is_some()
            || self.associations != 0
            || self.association_head.is_some()
        {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

impl DeckRecord {
    pub(super) fn observation(&self, id: DeckId) -> DeckObservation {
        DeckObservation {
            custody: self.custody.map(|slot| CustodyPosition::new(id, slot)),
            phase: self.gate.phase(),
        }
    }
}
