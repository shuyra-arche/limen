//! Admission and retained execution on one Deck.
use super::{Error, Phase};
pub(super) struct DeckGate {
    phase: Phase,
    // These are different responsibilities. A rollback only clears a
    // preparation; Unit Ended clears the published Seat.
    pub(super) prepared: usize,
    pub(super) published: usize,
}

impl DeckGate {
    pub(super) const fn new() -> Self {
        Self {
            phase: Phase::Living,
            prepared: 0,
            published: 0,
        }
    }

    pub(super) fn phase(&self) -> Phase {
        self.phase
    }

    pub(super) fn close(&mut self) {
        if self.phase == Phase::Living {
            self.phase = Phase::Closing;
        }
    }

    pub(super) fn begin_drain(&mut self) -> Result<Phase, Error> {
        match self.phase {
            Phase::Living => Err(Error::State),
            Phase::Closing if self.prepared != 0 || self.published != 0 => Ok(Phase::Closing),
            Phase::Closing | Phase::Draining => {
                debug_assert_eq!((self.prepared, self.published), (0, 0));
                self.phase = Phase::Draining;
                Ok(Phase::Draining)
            }
        }
    }

    pub(super) fn check_draining(&self) -> Result<(), Error> {
        match self.phase {
            Phase::Living => Err(Error::State),
            Phase::Closing => Err(Error::Busy),
            Phase::Draining => Ok(()),
        }
    }

    pub(super) fn prepare(&mut self) {
        assert_eq!(self.phase, Phase::Living, "new Seat admission");
        self.prepared += 1;
    }

    pub(super) fn publish(&mut self) {
        assert_eq!(self.phase, Phase::Living, "original Seat admission");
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
