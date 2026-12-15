//! Ordinary Cell access from issue or direct adoption through settlement.
//! A prepared Use already counts against exclusivity. Care's separately
//! prepaid exception is outside this count but must also drain before sync.
use crate::basis::cell::{
    ByteRange, CellId, CellPermit, Error, GenerationTable, Key, ReserveError, Rights, Use,
    UseConsumer, UseId, UseRecord, care, ptr,
};
use crate::basis::pend::HoldingAccess;

mod adoption;
mod discovery;
mod issue;
mod record;
mod snapshot;
mod store;

pub(crate) use adoption::{AdoptedUse, UseCandidate};
pub use discovery::{UseCursor, UseDiscovery};
pub use issue::UseReceiver;
pub(in crate::basis::cell) use record::UseState;
pub use store::UseStorage;

enum Usage {
    NonExclusive { retained: usize },
    Exclusive,
}

pub(in crate::basis::cell) struct OrdinaryAccesses {
    scope: usize,
    entries: GenerationTable<'static, usize, UseRecord<UseState>>,
    usage: Usage,
    // The exclusive maintenance exception is prepaid independently of
    // ordinary access capacity, including a completely full ordinary store.
    pub(in crate::basis::cell) exception: care::usage::ExceptionSlot,
}

impl OrdinaryAccesses {
    pub(in crate::basis::cell) fn prepare(
        &mut self,
        cell: CellId,
        range: ByteRange,
        rights: Rights,
        receiver: &'static UseReceiver,
        source: HoldingAccess<CellPermit>,
    ) -> Result<Use, Error> {
        let Usage::NonExclusive { retained } = &mut self.usage else {
            return Err(Error::Occupied);
        };
        let reservation = self.entries.reserve().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        let key = reservation.key();
        let id = UseId(Key::new(cell, key.slot(), key.generation()));
        let (record, access) =
            UseRecord::prepare(id, range, rights, UseState::Issued { receiver, source });
        self.entries
            .publish(reservation, record)
            .expect("original reserved access position");
        *retained += 1;
        Ok(access)
    }

    /// Preflight the exact access for a direct, exclusive acceptance.
    /// No separate preparation is published in this combined operation.
    pub(in crate::basis::cell) fn direct_position(&self, cell: CellId) -> Result<UseId, Error> {
        if !matches!(self.usage, Usage::NonExclusive { retained: 0 }) {
            return Err(Error::Occupied);
        }
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(UseId(Key::new(cell, key.slot(), key.generation())))
    }

    /// All participants, including the persistent authorization edges, were
    /// preflighted under the same Turn before the first publication.
    pub(in crate::basis::cell) fn publish_direct(
        &mut self,
        id: UseId,
        range: ByteRange,
        rights: Rights,
        consumer: UseConsumer,
    ) -> Use {
        assert_eq!(self.direct_position(id.0.scope()), Ok(id));
        let reservation = self.entries.reserve().expect("preflighted direct access");
        let (record, access) = UseRecord::prepare(id, range, rights, UseState::Adopted(consumer));
        self.entries
            .publish(reservation, record)
            .expect("original direct access");
        self.usage = Usage::Exclusive;
        access
    }

    pub(in crate::basis::cell) fn cancel(
        &mut self,
        access: &Use,
        receiver: &UseReceiver,
    ) -> Result<(), Error> {
        let key = self.key(access.id);
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        let original = match record.state {
            UseState::Issued { receiver, .. } => receiver,
            UseState::Adopted(_) => return Err(Error::Scope),
        };
        if !ptr::eq(original, receiver) {
            return Err(Error::Scope);
        }
        record.check(access)?;
        debug_assert!(matches!(self.usage, Usage::NonExclusive { .. }));
        self.remove(key);
        Ok(())
    }

    fn prepared(
        &self,
        id: UseId,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
    ) -> Result<&UseRecord<UseState>, Error> {
        let record = self.original(id)?;
        if !matches!(record.state, UseState::Issued { receiver: r, source: s } if core::ptr::eq(r, receiver) && s == source)
        {
            return Err(Error::Scope);
        }
        Ok(record)
    }

    fn check_prepared(
        &self,
        access: &Use,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        self.original(access.id)?
            .check_prepared_ordinary(access, receiver, source, range, rights)
    }

    fn accepted(&self, access: &Use, consumer: UseConsumer) -> Result<&UseRecord<UseState>, Error> {
        let record = self.original(access.id)?;
        record.check_consumer(access, consumer)?;
        Ok(record)
    }

    pub(in crate::basis::cell) fn narrow(&mut self, id: UseId) -> Result<(), Error> {
        self.original_mut(id)?.narrow()
    }

    pub(in crate::basis::cell) fn accept(
        &mut self,
        access: &Use,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
        consumer: UseConsumer,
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

    pub(in crate::basis::cell) fn settle(&mut self, access: UseId) {
        let key = self.key(access);
        let record = self.entries.get(key).expect("validated accepted access");
        assert_eq!(record.id, access);
        assert!(matches!(record.state, UseState::Adopted(_)));
        self.remove(key);
    }

    fn remove(&mut self, key: Key<usize>) {
        self.release_position(key);
        match &mut self.usage {
            Usage::NonExclusive { retained } => *retained -= 1,
            Usage::Exclusive => self.usage = Usage::NonExclusive { retained: 0 },
        }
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
