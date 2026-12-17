//! Generational Deck slots and original index placement.
use super::{Deck, DeckId, Decks, Error, NestId, Phase};
use crate::utils::identity::treaty::{Key, ReserveError, Slot, TableStorage};

pub type DeckStorage<const N: usize> = TableStorage<Deck, N>;

impl Decks {
    pub(super) fn next_id(&self, nest: NestId) -> Result<DeckId, Error> {
        let key = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(DeckId::at(nest, key))
    }
    pub(super) fn publish(&mut self, id: DeckId, custody: Option<Slot>) {
        let key = id.directory_position();
        let reservation = self.records.reserve().expect("preflighted Deck");
        assert_eq!(reservation.key(), key);
        assert!(
            self.records
                .publish(
                    reservation,
                    Deck {
                        custody,
                        phase: Phase::Living,
                        prepared: 0,
                        published: 0,
                        links: super::Members::new(),
                        views: super::Members::new(),
                    }
                )
                .is_ok()
        );
    }
    pub(super) fn release(&mut self, key: Key<()>) {
        self.records.remove_settled(key).expect("settled Deck");
    }
}
