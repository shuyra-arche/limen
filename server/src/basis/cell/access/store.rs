//! Prepaid access positions owned by one Cell.
use super::super::{
    AccessConsumer, AccessId, AccessPreparation, AccessRecord, AccessState, ByteRange, CellAccess,
    CellId, Entry, Error, GenerationTable, Key, ReserveError, Rights, Slot, maintenance, ptr,
};
use super::CellPermit;
use crate::basis::pend::HoldingAccess;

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

enum Usage {
    NonExclusive { retained: usize },
    Exclusive,
}

pub(in crate::basis::cell) struct OrdinaryAccesses {
    scope: usize,
    entries: GenerationTable<'static, usize, AccessRecord>,
    usage: Usage,
    // The exclusive maintenance exception is prepaid independently of
    // ordinary access capacity, including a completely full ordinary store.
    pub(in crate::basis::cell) exception: maintenance::access::ExceptionSlot,
}

impl OrdinaryAccesses {
    pub(in crate::basis::cell) fn new<const CAPACITY: usize>(
        storage: &'static mut AccessStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        if Slot::new(CAPACITY).is_none() {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            scope,
            entries,
            usage: Usage::NonExclusive { retained: 0 },
            exception: Default::default(),
        })
    }

    pub(in crate::basis::cell) fn prepare(
        &mut self,
        cell: CellId,
        range: ByteRange,
        rights: Rights,
        receiver: &'static AccessPreparation,
        source: HoldingAccess<CellPermit>,
    ) -> Result<CellAccess, Error> {
        let Usage::NonExclusive { retained } = &mut self.usage else {
            return Err(Error::Occupied);
        };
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
        *retained += 1;
        Ok(access)
    }

    /// Preflight the exact access for a direct, exclusive acceptance.
    /// No separate preparation is published in this combined operation.
    pub(in crate::basis::cell) fn direct_position(&self, cell: CellId) -> Result<AccessId, Error> {
        if !matches!(self.usage, Usage::NonExclusive { retained: 0 }) {
            return Err(Error::Occupied);
        }
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(AccessId(Key::new(cell, key.slot(), key.generation())))
    }

    /// All participants, including the persistent authorization edges, were
    /// preflighted under the same Turn before the first publication.
    pub(in crate::basis::cell) fn publish_direct(
        &mut self,
        id: AccessId,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
    ) -> CellAccess {
        assert_eq!(self.direct_position(id.0.scope()), Ok(id));
        let reservation = self.entries.reserve().expect("preflighted direct access");
        let (record, access) =
            AccessRecord::prepare(id, range, rights, AccessState::Accepted(consumer));
        self.entries
            .publish(reservation, record)
            .expect("original direct access");
        self.usage = Usage::Exclusive;
        access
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
            AccessState::Accepted(_) => return Err(Error::Scope),
        };
        if !ptr::eq(original, receiver) {
            return Err(Error::Scope);
        }
        record.check(access)?;
        debug_assert!(matches!(self.usage, Usage::NonExclusive { .. }));
        self.remove(key);
        Ok(())
    }

    fn key(&self, access: AccessId) -> Key<usize> {
        let id = access.0;
        Key::new(self.scope, id.slot(), id.generation())
    }

    pub(super) fn prepared(
        &self,
        id: AccessId,
        receiver: &AccessPreparation,
        source: HoldingAccess<CellPermit>,
    ) -> Result<&AccessRecord, Error> {
        let record = self.original(id)?;
        if !matches!(record.state, AccessState::Prepared { receiver: r, source: s } if core::ptr::eq(r, receiver) && s == source)
        {
            return Err(Error::Scope);
        }
        Ok(record)
    }

    pub(super) fn check_prepared(
        &self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        self.original(access.id)?
            .check_prepared_ordinary(access, receiver, source, range, rights)
    }

    pub(super) fn accepted(
        &self,
        access: &CellAccess,
        consumer: AccessConsumer,
    ) -> Result<&AccessRecord, Error> {
        let record = self.original(access.id)?;
        record.check_consumer(access, consumer)?;
        Ok(record)
    }

    fn original(&self, id: AccessId) -> Result<&AccessRecord, Error> {
        self.entries
            .get(self.key(id))
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    pub(in crate::basis::cell) fn narrow(&mut self, id: AccessId) -> Result<(), Error> {
        self.original_mut(id)?.narrow()
    }

    fn original_mut(&mut self, id: AccessId) -> Result<&mut AccessRecord, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|record| record.id == id)
            .ok_or(Error::Scope)
    }

    pub(in crate::basis::cell) fn accept(
        &mut self,
        access: &CellAccess,
        receiver: &AccessPreparation,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
        exclusive: bool,
    ) -> Result<(), Error> {
        let Usage::NonExclusive { retained } = self.usage else {
            return Err(Error::Occupied);
        };
        if exclusive && retained != 1 {
            return Err(Error::Occupied);
        }
        self.original_mut(access.id)?
            .accept_ordinary(access, receiver, source, range, rights, consumer)?;
        if exclusive {
            self.usage = Usage::Exclusive;
        }
        Ok(())
    }

    pub(in crate::basis::cell) fn settle(&mut self, access: AccessId) {
        let key = self.key(access);
        let record = self.entries.get(key).expect("validated accepted access");
        assert_eq!(record.id, access);
        assert!(matches!(record.state, AccessState::Accepted(_)));
        self.remove(key);
    }

    fn remove(&mut self, key: Key<usize>) {
        self.entries.detach(key).expect("validated access");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached access");
        self.entries
            .release(reclamation)
            .expect("settled access position");
        match &mut self.usage {
            Usage::NonExclusive { retained } => *retained -= 1,
            Usage::Exclusive => self.usage = Usage::NonExclusive { retained: 0 },
        }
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
        matches!(self.usage, Usage::NonExclusive { retained: 0 })
    }

    pub(in crate::basis::cell) fn is_empty(&self) -> bool {
        if self.exception.current().is_some() {
            return false;
        }
        self.ordinary_empty()
    }
}
