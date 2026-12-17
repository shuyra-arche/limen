//! General Cell access from issue or direct adoption through settlement.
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

pub(in crate::basis::cell) struct GeneralUses {
    entries: GenerationTable<'static, usize, UseRecord<UseState>>,
    // Exclusive admission requires the sole occupied position. Shared
    // access can also be alone, so the mode cannot be inferred from count.
    exclusive: bool,
    // The exclusive maintenance exception is prepaid independently of
    // general access capacity, including a completely full general store.
    pub(in crate::basis::cell) exception: care::usage::ExceptionSlot,
}

impl GeneralUses {
    pub(in crate::basis::cell) fn prepare(
        &mut self,
        cell: CellId,
        range: ByteRange,
        rights: Rights,
        receiver: &'static UseReceiver,
        source: HoldingAccess<CellPermit>,
    ) -> Result<Use, Error> {
        if self.exclusive {
            return Err(Error::Occupied);
        }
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
        Ok(access)
    }

    /// Preflight the exact access for a direct, exclusive acceptance.
    /// No separate preparation is published in this combined operation.
    pub(in crate::basis::cell) fn direct_position(&self, cell: CellId) -> Result<UseId, Error> {
        if !self.entries.is_empty() {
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
        self.exclusive = true;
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
        debug_assert!(!self.exclusive);
        self.remove(key);
        Ok(())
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
            .check_issued_general(access, receiver, source, range, rights)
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
        if self.exclusive || (exclusive && self.entries.occupied() != 1) {
            return Err(Error::Occupied);
        }
        self.original_mut(access.id)?
            .adopt_general(access, receiver, source, range, rights, consumer)?;
        if exclusive {
            self.exclusive = true;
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
        self.entries.remove_settled(key).expect("validated access");
        self.exclusive = false;
    }

    pub(in crate::basis::cell) fn general_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(in crate::basis::cell) fn is_empty(&self) -> bool {
        if self.exception.current().is_some() {
            return false;
        }
        self.general_empty()
    }
}
