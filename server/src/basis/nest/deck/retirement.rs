//! Drain and return the exact original Deck custody.
use super::{DeckId, Error, Nest, NestId, Phase, Slot, State};
use crate::metal::identity::treaty::Key;

impl State {
    pub(crate) fn begin_deck_retirement(&mut self, id: DeckId) -> Result<Phase, Error> {
        self.deck_record(id)?.gate.begin_drain()
    }

    /// Only the actual owner, after native return, can settle this custody.
    /// Consume the Deck and its exact custody together; a rejection leaves
    /// both in place. The original links and Views must already be settled.
    pub(crate) fn finish_deck_custody(&mut self, id: DeckId, slot: Slot) -> Result<(), Error> {
        self.check_custody(id, slot)?;
        self.settle_deck(id, Some(slot))
    }
    pub(crate) fn close_deck(&mut self, id: DeckId) -> Result<(), Error> {
        self.close_deck_links(id)?;
        self.deck_record(id)?.gate.close();
        Ok(())
    }

    fn settle_deck(&mut self, id: DeckId, custody: Option<Slot>) -> Result<(), Error> {
        // The provider settles its own exclusions before returning custody.
        // A requester's independent exclusion may retain this generation's
        // range after the External tree and Deck themselves have returned.
        let record = self.deck_record(id)?;
        record.gate.check_draining()?;
        record.check_edges_settled()?;
        if record.custody != custody {
            return Err(Error::Busy);
        }
        self.contexts.index.settle(self.contexts.index.key(id));
        Ok(())
    }

    pub(crate) fn settle_rootless_deck(&mut self, id: DeckId) -> Result<(), Error> {
        let record = self.deck_record(id)?;
        if record.custody.is_some() {
            return Err(Error::Busy);
        }
        // No provider may be awaited for a logical-only Deck, but its
        // original Seats and other retained edges still have to settle.
        if record.gate.begin_drain()? != Phase::Draining {
            return Err(Error::Busy);
        }
        self.settle_deck(id, None)
    }
    /// Inspect one logical position; actual owners independently finish native work.
    pub(crate) fn drain_rootless_deck(&mut self, nest: NestId) -> Result<bool, Error> {
        let index = &mut self.contexts.index;
        if index.live == 0 {
            return Ok(false);
        }
        let cursor = index.cursor;
        index.cursor = (cursor + 1) % index.records.capacity();
        if let Some((key, _)) = index.records.published_at(cursor) {
            let id = DeckId::at(nest, Key::new((), key.slot(), key.generation()));
            self.close_deck(id)?;
            match self.settle_rootless_deck(id) {
                Ok(()) | Err(Error::Busy) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }
}
impl Nest {
    pub fn close_deck(&self, id: DeckId) -> Result<(), Error> {
        self.state.acquire(|state| state.close_deck(id))?
    }
}
