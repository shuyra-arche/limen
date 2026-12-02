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

pub(in crate::basis::cell) enum AccessStore {
    Table(Option<AccessRecord<AccessPhase>>),
    Ordinary(OrdinaryAccesses),
}

pub(in crate::basis::cell) struct OrdinaryAccesses {
    pub(in crate::basis::cell) scope: usize,
    pub(in crate::basis::cell) entries: GenerationTable<'static, usize, AccessRecord>,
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
        let id = access.id.0;
        let key = Key::new(self.scope, id.slot(), id.generation());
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
        self.remove(key);
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn original(
        &mut self,
        id: AccessId,
    ) -> Result<&mut AccessRecord, Error> {
        let key = Key::new(self.scope, id.0.slot(), id.0.generation());
        self.entries
            .get_mut(key)
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn retained(&self) -> usize {
        self.retained
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn accept_shared(
        &mut self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: &CellOrigin,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
    ) -> Result<(), Error> {
        if self.exclusive {
            return Err(Error::Occupied);
        }
        self.original(access.id)?
            .accept_ordinary(access, receiver, source, range, rights, consumer)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn accept_exclusive(
        &mut self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: &CellOrigin,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
    ) -> Result<(), Error> {
        if self.retained != 1 {
            return Err(Error::Occupied);
        }
        self.accept_shared(access, receiver, source, range, rights, consumer)?;
        self.exclusive = true;
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis::cell) fn settle(
        &mut self,
        access: &CellAccess,
        consumer: AccessConsumer,
    ) -> Result<(), Error> {
        self.original(access.id)?.check_consumer(access, consumer)?;
        let id = access.id.0;
        let key = Key::new(self.scope, id.slot(), id.generation());
        if self.exclusive {
            assert_eq!(self.retained, 1);
        }
        self.remove(key);
        self.exclusive = false;
        Ok(())
    }

    fn remove(&mut self, key: Key<usize>) {
        self.entries.detach(key).expect("validated access");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached access");
        self.entries
            .release(reclamation)
            .expect("settled access position");
        self.retained -= 1;
    }
}

impl AccessStore {
    pub(in crate::basis::cell) fn is_empty(&self) -> bool {
        match self {
            Self::Table(record) => record.is_none(),
            Self::Ordinary(store) => {
                #[cfg(any(limen_cooperative, test))]
                if store.exception.is_some() {
                    return false;
                }
                store.retained == 0
            }
        }
    }

    pub(in crate::basis::cell) fn table(
        &self,
    ) -> Result<&Option<AccessRecord<AccessPhase>>, Error> {
        match self {
            Self::Table(record) => Ok(record),
            Self::Ordinary(_) => Err(Error::Scope),
        }
    }

    pub(in crate::basis::cell) fn table_mut(
        &mut self,
    ) -> Result<&mut Option<AccessRecord<AccessPhase>>, Error> {
        match self {
            Self::Table(record) => Ok(record),
            Self::Ordinary(_) => Err(Error::Scope),
        }
    }

    pub(in crate::basis::cell) fn ordinary(&mut self) -> Result<&mut OrdinaryAccesses, Error> {
        match self {
            Self::Ordinary(store) => Ok(store),
            Self::Table(_) => Err(Error::Scope),
        }
    }

    pub(in crate::basis::cell) fn table_accepted(
        &self,
        access: &CellAccess,
    ) -> Result<&AccessRecord<AccessPhase>, Error> {
        let record = self.table()?.as_ref().ok_or(Error::Access)?;
        record.check(access)?;
        if record.state != AccessPhase::Accepted {
            return Err(Error::Access);
        }
        Ok(record)
    }
}
