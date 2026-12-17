//! General Cell access from issue or direct adoption through settlement.
//! A prepared Use already counts against exclusivity. Care's separately
//! prepaid exception is outside this count but must also drain before sync.
use crate::basis::cell::{
    Audience, ByteRange, CellId, CellPermit, CellStorage, CellTurn, Error, Generation,
    GenerationTable, Key, ReserveError, Rights, UseConsumer, UseId, care, ptr,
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
use record::{UseRecord, UseState};
pub use store::UseStorage;

/// The sole credential moves from the receiver to the actual consumer.
/// Its Cell reference supplies the address and keeps the original reachable.
/// A local position may be used only after matching the held instance.
#[must_use]
struct Use {
    slot: &'static CellStorage,
    generation: Generation,
    key: Key<()>,
    audience: Audience,
}

impl Use {
    fn id(&self) -> UseId {
        UseId(self.key.in_scope(CellId {
            slot: ptr::from_ref(self.slot).addr(),
            generation: self.generation,
        }))
    }

    fn position(&self, held: &CellTurn<'_>) -> Result<Key<()>, Error> {
        if !ptr::eq(self.slot, held.slot) || held.state.generation != Some(self.generation) {
            return Err(Error::Scope);
        }
        Ok(self.key)
    }
}

pub(in crate::basis::cell) struct GeneralUses {
    entries: GenerationTable<'static, (), UseRecord>,
    // Exclusive admission requires the sole occupied position. Shared
    // access can also be alone, so the mode cannot be inferred from count.
    exclusive: bool,
    // The exclusive maintenance exception is prepaid independently of
    // general access capacity, including a completely full general store.
    pub(super) exception:
        crate::utils::identity::treaty::LocalPosition<Option<care::usage::ReceiverId>>,
}

impl GeneralUses {
    pub(in crate::basis::cell) fn prepare(
        &mut self,
        range: ByteRange,
        rights: Rights,
        receiver: &'static UseReceiver,
        source: HoldingAccess<CellPermit>,
    ) -> Result<Key<()>, Error> {
        if self.exclusive {
            return Err(Error::Occupied);
        }
        let reservation = self.entries.reserve().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        let key = reservation.key();
        self.entries
            .publish(
                reservation,
                UseRecord {
                    range,
                    rights,
                    state: UseState::Issued { receiver, source },
                },
            )
            .expect("original reserved access position");
        Ok(key)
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
        Ok(UseId(key.in_scope(cell)))
    }

    /// All participants, including the persistent authorization edges, were
    /// preflighted under the same Turn before the first publication.
    pub(in crate::basis::cell) fn publish_direct(
        &mut self,
        id: UseId,
        range: ByteRange,
        rights: Rights,
        consumer: UseConsumer,
    ) -> Key<()> {
        assert_eq!(self.direct_position(id.0.scope()), Ok(id));
        let reservation = self.entries.reserve().expect("preflighted direct access");
        let key = reservation.key();
        self.entries
            .publish(
                reservation,
                UseRecord {
                    range,
                    rights,
                    state: UseState::Adopted(consumer),
                },
            )
            .expect("original direct access");
        self.exclusive = true;
        key
    }

    pub(in crate::basis::cell) fn cancel(
        &mut self,
        key: Key<()>,
        receiver: &UseReceiver,
    ) -> Result<(), Error> {
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        let original = match record.state {
            UseState::Issued { receiver, .. } => receiver,
            UseState::Adopted(_) => return Err(Error::Scope),
        };
        if !ptr::eq(original, receiver) {
            return Err(Error::Scope);
        }
        debug_assert!(!self.exclusive);
        self.remove(key);
        Ok(())
    }

    fn check_prepared(
        &self,
        key: Key<()>,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        self.entries
            .get(key)
            .ok_or(Error::Scope)?
            .check_issued(receiver, source, range, rights)
    }

    pub(in crate::basis::cell) fn accepted(
        &self,
        key: Key<()>,
        consumer: UseConsumer,
    ) -> Result<&UseRecord, Error> {
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        record.check_consumer(consumer)?;
        Ok(record)
    }

    pub(in crate::basis::cell) fn accept(
        &mut self,
        key: Key<()>,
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
        self.entries
            .get_mut(key)
            .ok_or(Error::Scope)?
            .adopt(receiver, source, range, rights, consumer)?;
        if exclusive {
            self.exclusive = true;
        }
        Ok(())
    }

    pub(in crate::basis::cell) fn settle(&mut self, key: Key<()>) {
        let record = self.entries.get(key).expect("validated accepted access");
        assert!(matches!(record.state, UseState::Adopted(_)));
        self.remove(key);
    }

    fn remove(&mut self, key: Key<()>) {
        self.entries.remove_settled(key).expect("validated access");
        self.exclusive = false;
    }

    pub(in crate::basis::cell) fn general_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(in crate::basis::cell) fn is_empty(&self) -> bool {
        self.exception.state.is_none() && self.general_empty()
    }
}
