//! Generational Deck slots and original index placement.
use super::{Deck, DeckId, Decks, Error, NestId, Phase};
use crate::utils::identity::treaty::{Key, Slot, TableStorage};

pub type DeckStorage<const N: usize> = TableStorage<Deck, N>;

impl Decks {
    pub(super) fn next_id(&self, nest: NestId) -> Result<DeckId, Error> {
        DeckId::next(nest, &self.records)
    }
    pub(super) fn publish(&mut self, id: DeckId, custody: Option<Slot>) {
        let key = id.local();
        self.records.publish_next(
            key,
            Deck {
                custody,
                phase: Phase::Living,
                prepared: 0,
                published: 0,
                links: super::Members::new(),
                views: super::Members::new(),
            },
        );
    }
    pub(super) fn release(&mut self, key: Key<()>) {
        self.records.remove_settled(key).expect("settled Deck");
    }
}
