//! Prepaid access positions owned by one Cell.
use super::super::*;

/// Explicitly supplied ordinary Cell access metadata, not data-page storage.
/// It stays with the stable Cell position across instance reuse.
pub struct AccessStorage<const CAPACITY: usize> {
    entries: [Entry<AccessRecord>; CAPACITY],
}

impl<const CAPACITY: usize> AccessStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for AccessStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(in crate::basis::cell) struct OrdinaryAccesses {
    scope: usize,
    entries: GenerationTable<'static, usize, AccessRecord>,
    retained: usize,
    #[cfg(any(limen_cooperative, test))]
    exclusive: bool,
    // The exclusive maintenance exception is prepaid independently of
    // ordinary access capacity, including a completely full ordinary store.
    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) exception: Option<maintenance::access::Exception>,
    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) exception_generation: Option<Generation>,
}

impl OrdinaryAccesses {
    pub(in crate::basis::cell) fn new<const CAPACITY: usize>(
        storage: &'static mut AccessStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        #[cfg(any(limen_cooperative, test))]
        if Slot::new(CAPACITY).is_none() {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            scope,
            entries,
            retained: 0,
            #[cfg(any(limen_cooperative, test))]
            exclusive: false,
            #[cfg(any(limen_cooperative, test))]
            exception: None,
            #[cfg(any(limen_cooperative, test))]
            exception_generation: None,
        })
    }

    pub(in crate::basis::cell) fn prepare(
        &mut self,
        cell: CellId,
        range: ByteRange,
        rights: Rights,
        receiver: &'static AccessPreparation,
        source: &'static CellOrigin,
    ) -> Result<CellAccess, Error> {
        #[cfg(any(limen_cooperative, test))]
        if self.exclusive {
            return Err(Error::Occupied);
        }
        let reservation = self.entries.reserve().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        let key = reservation.key();
        let id = AccessId(Key::new(cell, key.slot(), key.generation()));
        let (record, access) = AccessRecord::prepare(
            id,
            range,
            rights,
            AccessState::Prepared { receiver, source },
        );
        self.entries
            .publish(reservation, record)
            .expect("original reserved access position");
        self.retained += 1;
        Ok(access)
    }

    pub(in crate::basis::cell) fn cancel(
        &mut self,
        access: &CellAccess,
        receiver: &AccessPreparation,
    ) -> Result<(), Error> {
        let key = self.key(access.id);
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        let original = match record.state {
            AccessState::Prepared { receiver, .. } => receiver,
            #[cfg(any(limen_cooperative, test))]
            AccessState::Accepted(_) => return Err(Error::Scope),
        };
        if !ptr::eq(original, receiver) {
            return Err(Error::Scope);
        }
        record.check(access)?;
        #[cfg(any(limen_cooperative, test))]
        debug_assert!(!self.exclusive);
        self.remove(key);
        Ok(())
    }

    fn key(&self, access: AccessId) -> Key<usize> {
        let id = access.0;
        Key::new(self.scope, id.slot(), id.generation())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn original(
        &mut self,
        id: AccessId,
    ) -> Result<&mut AccessRecord, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn accept(
        &mut self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: &CellOrigin,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
        exclusive: bool,
    ) -> Result<(), Error> {
        if self.exclusive || (exclusive && self.retained != 1) {
            return Err(Error::Occupied);
        }
        self.original(access.id)?
            .accept_ordinary(access, receiver, source, range, rights, consumer)?;
        self.exclusive = exclusive;
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn settle(&mut self, access: AccessId) {
        let key = self.key(access);
        let record = self.entries.get(key).expect("validated accepted access");
        assert_eq!(record.id, access);
        assert!(matches!(record.state, AccessState::Accepted(_)));
        self.remove(key);
        if self.exclusive {
            assert_eq!(self.retained, 0);
            self.exclusive = false;
        }
    }

    fn remove(&mut self, key: Key<usize>) {
        self.entries.detach(key).expect("validated access");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached access");
        self.entries
            .release(reclamation)
            .expect("settled access position");
        self.retained -= 1;
    }

    pub(in crate::basis::cell) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    pub(in crate::basis::cell) fn published_at(
        &self,
        index: usize,
    ) -> Option<(Key<usize>, &AccessRecord)> {
        self.entries.published_at(index)
    }

    pub(in crate::basis::cell) fn ordinary_empty(&self) -> bool {
        self.retained == 0
    }

    pub(in crate::basis::cell) fn is_empty(&self) -> bool {
        #[cfg(any(limen_cooperative, test))]
        if self.exception.is_some() {
            return false;
        }
        self.ordinary_empty()
    }
}
