//! Generational Deck slots and original index placement.
use super::{Deck, DeckGate, DeckId, Decks, Error, NestId};
use crate::utils::identity::treaty::{Entry, Key, ReserveError, Slot};

pub struct DeckStorage<const N: usize> {
    pub(super) records: [Entry<Deck>; N],
}
impl<const N: usize> DeckStorage<N> {
    pub const fn new() -> Self {
        Self {
            records: [const { Entry::EMPTY }; N],
        }
    }
}
impl<const N: usize> Default for DeckStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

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
                        gate: DeckGate::new(),
                        links: super::Members::new(),
                        views: super::Members::new(),
                    }
                )
                .is_ok()
        );
        self.live += 1;
    }
    pub(super) fn release(&mut self, key: Key<()>) {
        self.records.detach(key).expect("original withdrawn Deck");
        let (done, _) = self.records.reclaim(key).expect("detached Deck");
        self.records.release(done).expect("original Deck slot");
        self.live -= 1;
    }
}
