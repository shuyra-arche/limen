//! Drain and return the exact original Deck custody.
use super::{Deck, DeckId, Decks, Error, NestId, NestStorage, Phase, Slot, State};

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
}

impl State {
    pub(crate) fn begin_deck_retirement(&mut self, id: DeckId) -> Result<Phase, Error> {
        self.deck_mut(id)?.begin_drain()
    }

    /// Only the actual owner, after native return, can settle this custody.
    /// Consume the Deck and its exact custody together; a rejection leaves
    /// both in place. The original links and Views must already be settled.
    pub(crate) fn finish_deck_custody(&mut self, id: DeckId, slot: Slot) -> Result<(), Error> {
        self.deck(id)?.check_custody(slot)?;
        self.decks.settle(id, Some(slot))
    }
    pub(crate) fn close_deck(&mut self, id: DeckId) -> Result<(), Error> {
        self.nest(id.nest())?;
        self.decks.close(id)
    }
}

impl Decks {
    // The caller must already have checked the parent generation under this Turn.
    fn close(&mut self, id: DeckId) -> Result<(), Error> {
        let key = id.directory_position();
        let deck = self.records.get_mut(key).ok_or(Error::Gone)?;
        self.links.close_all(deck.links.head());
        deck.phase.close();
        Ok(())
    }
    fn settle(&mut self, id: DeckId, custody: Option<Slot>) -> Result<(), Error> {
        // Independent pier exclusions can outlive the Deck and its native tree.
        let key = id.directory_position();
        let deck = self.records.get(key).ok_or(Error::Gone)?;
        match deck.phase {
            Phase::Living => return Err(Error::State),
            Phase::Closing => return Err(Error::Busy),
            Phase::Draining => (),
        }
        deck.check_edges_settled()?;
        if deck.custody != custody {
            return Err(Error::Busy);
        }
        self.release(key);
        Ok(())
    }
    fn settle_rootless(&mut self, id: DeckId) -> Result<(), Error> {
        let key = id.directory_position();
        let deck = self.records.get_mut(key).ok_or(Error::Gone)?;
        if deck.custody.is_some() || deck.begin_drain()? != Phase::Draining {
            return Err(Error::Busy);
        }
        self.settle(id, None)
    }
    /// Inspect one logical position; actual owners independently finish native work.
    pub(in crate::basis::nest) fn drain_one(&mut self, nest: NestId) -> Result<bool, Error> {
        if self.is_empty() {
            return Ok(false);
        }
        let cursor = self.cursor;
        self.cursor = (cursor + 1) % self.records.capacity();
        if let Some((key, _)) = self.records.published_at(cursor) {
            let id = DeckId::at(nest, key);
            self.close(id)?;
            match self.settle_rootless(id) {
                Ok(()) | Err(Error::Busy) => (),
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
            state.nest(id.nest())?;
            state.decks.settle_rootless(id)
        })?
    }
}
