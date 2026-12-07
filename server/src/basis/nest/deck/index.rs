//! Generational Deck slots and original index placement.
use super::{DeckGate, DeckId, DeckRecord, Error, NestId};
use crate::metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot};

pub struct DeckStorage<const N: usize> {
    pub(super) records: [Entry<DeckRecord>; N],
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

pub(super) struct DeckIndex {
    scope: usize,
    pub(super) records: GenerationTable<'static, usize, DeckRecord>,
    pub(super) live: usize,
    pub(super) cursor: usize,
}
impl DeckIndex {
    pub(super) fn new<const N: usize>(storage: &'static mut DeckStorage<N>) -> Result<Self, Error> {
        let scope = core::ptr::from_ref(storage).addr();
        Ok(Self {
            scope,
            records: GenerationTable::new(scope, &mut storage.records)
                .map_err(|_| Error::Capacity)?,
            live: 0,
            cursor: 0,
        })
    }
    pub(super) fn next_id(&self, nest: NestId) -> Result<DeckId, Error> {
        let key = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(DeckId::at(nest, Key::new((), key.slot(), key.generation())))
    }
    pub(super) fn publish(&mut self, id: DeckId, custody: Option<Slot>) {
        let key = self.key(id);
        let reservation = self.records.reserve().expect("preflighted Context");
        assert_eq!(reservation.key(), key);
        assert!(
            self.records
                .publish(
                    reservation,
                    DeckRecord {
                        custody,
                        gate: DeckGate::new(),
                        associations: 0,
                        association_head: None,
                        projections: 0,
                        projection_head: None,
                    }
                )
                .is_ok()
        );
        self.live += 1;
    }
    pub(super) fn publish_empty(&mut self, id: DeckId) {
        self.publish(id, None);
    }
    pub(super) fn settle(&mut self, key: Key<usize>) {
        self.records
            .detach(key)
            .expect("original withdrawn Context");
        let (done, _) = self.records.reclaim(key).expect("detached Context");
        self.records.release(done).expect("original Context slot");
        self.live -= 1;
    }
    pub(super) fn is_empty(&self) -> bool {
        self.live == 0
    }
    pub(super) fn key(&self, id: DeckId) -> Key<usize> {
        let key = id.directory_position();
        Key::new(self.scope, key.slot(), key.generation())
    }
}
