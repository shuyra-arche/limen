//! Drain and return the exact original Deck custody.
use super::{Deck, DeckId, Decks, Error, NestStorage, Phase, Slot, State};

impl Deck {
    fn begin_drain(&mut self) -> Result<Phase, Error> {
        // This progress operation reports Closing while a Seat is retained.
        match self
            .phase
            .begin_drain(self.prepared != 0 || self.published != 0)
        {
            Ok(()) | Err(Error::Busy) => Ok(self.phase),
            Err(error) => Err(error),
        }
    }

    // A provider-owned Deck must wait for actual native return. A
    // rootless Deck needs no such acknowledgement but shares all edges.
    fn drain_rootless(&mut self) -> Result<(), Error> {
        if self.custody.is_some() || self.begin_drain()? != Phase::Draining {
            return Err(Error::Busy);
        }
        self.check_edges_settled()
    }
}

impl State {
    pub(crate) fn begin_deck_retirement(&mut self, id: DeckId) -> Result<Phase, Error> {
        self.deck_mut(id)?.begin_drain()
    }

    /// Only the actual owner, after native return, can settle this custody.
    /// Consume the Deck and its exact custody together; a rejection leaves
    /// both in place. The original links and Views must already be settled.
    pub(crate) fn finish_deck_custody(&mut self, id: DeckId, slot: Slot) -> Result<(), Error> {
        let deck = self.deck(id)?;
        deck.check_custody(slot)?;
        match deck.phase {
            Phase::Living => return Err(Error::State),
            Phase::Closing => return Err(Error::Busy),
            Phase::Draining => (),
        }
        deck.check_edges_settled()?;
        self.decks.release(id.directory_position());
        Ok(())
    }

    pub(crate) fn close_deck(&mut self, id: DeckId) -> Result<(), Error> {
        self.deck_mut(id)?.phase.close();
        Ok(())
    }
}

impl Decks {
    /// Inspect one logical position; actual owners independently finish native work.
    pub(in crate::basis::nest) fn drain_one(&mut self) -> Result<bool, Error> {
        if self.is_empty() {
            return Ok(false);
        }
        let cursor = self.cursor;
        self.cursor = (cursor + 1) % self.records.capacity();
        if let Some((key, _)) = self.records.published_at(cursor) {
            let deck = self.records.get_mut(key).expect("discovered Deck");
            deck.phase.close();
            match deck.drain_rootless() {
                Ok(()) => self.release(key),
                Err(Error::Busy) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }
}
impl NestStorage {
    pub fn close_deck(&self, id: DeckId) -> Result<(), Error> {
        self.state.acquire(|state| state.close_deck(id))?
    }

    /// After the exact Deck closes, any successor can return its logical slot.
    pub fn retire_empty_deck(&self, id: DeckId) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.deck_mut(id)?.drain_rootless()?;
            state.decks.release(id.directory_position());
            Ok(())
        })?
    }
}
