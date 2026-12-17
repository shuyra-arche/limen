//! Drain and return the exact original Deck custody.
use super::{DeckId, Decks, Error, NestId, NestStorage, Phase, Slot, State};
use crate::utils::identity::treaty::Key;

impl State {
    pub(crate) fn begin_deck_retirement(&mut self, id: DeckId) -> Result<Phase, Error> {
        self.deck_mut(id)?.gate.begin_drain()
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
        let key = self.index.key(id);
        let deck = self.index.records.get_mut(key).ok_or(Error::Gone)?;
        self.links.close_all(deck.links.head());
        deck.gate.close();
        Ok(())
    }
    fn settle(&mut self, id: DeckId, custody: Option<Slot>) -> Result<(), Error> {
        // Independent pier exclusions can outlive the Deck and its native tree.
        let key = self.index.key(id);
        let deck = self.index.records.get(key).ok_or(Error::Gone)?;
        deck.gate.check_draining()?;
        deck.check_edges_settled()?;
        if deck.custody != custody {
            return Err(Error::Busy);
        }
        self.index.settle(key);
        Ok(())
    }
    fn settle_rootless(&mut self, id: DeckId) -> Result<(), Error> {
        let key = self.index.key(id);
        let deck = self.index.records.get_mut(key).ok_or(Error::Gone)?;
        if deck.custody.is_some() || deck.gate.begin_drain()? != Phase::Draining {
            return Err(Error::Busy);
        }
        self.settle(id, None)
    }
    /// Inspect one logical position; actual owners independently finish native work.
    pub(in crate::basis::nest) fn drain_one(&mut self, nest: NestId) -> Result<bool, Error> {
        let index = &mut self.index;
        if index.live == 0 {
            return Ok(false);
        }
        let cursor = index.cursor;
        index.cursor = (cursor + 1) % index.records.capacity();
        if let Some((key, _)) = index.records.published_at(cursor) {
            let id = DeckId::at(nest, Key::new((), key.slot(), key.generation()));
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
