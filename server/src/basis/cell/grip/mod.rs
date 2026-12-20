//! A Grip follows one physical registration from its Palm to a consumer.
//! The Cell keeps the endpoint needed for cancellation or withdrawal.
//! Care has a separately prepaid position outside ordinary exclusivity.
use super::{
    ByteRange, CellId, CellPermit, CellStorage, CellTurn, Error, Generation, GenerationTable, Key,
    ReserveError, Rights, care, ptr,
};
use crate::basis::pend::HoldingAccess;

mod access;
mod audience;
mod id;
mod mark;
mod palm;
mod pool;
mod scan;

pub(crate) use access::{Access, Hint};
pub(crate) use audience::Audience;
pub use audience::Spec;
pub use id::{Consumer, Id};
use mark::{Mark, Owner};
pub use palm::Palm;
pub use pool::Pool;
pub use scan::{Scan, Step};

/// The one non-copyable registration. Its original position is checked
/// against both generations whenever a holder uses the local key.
#[must_use]
pub(crate) struct Grip {
    slot: &'static CellStorage,
    generation: Generation,
    key: Key<()>,
}

impl Grip {
    fn id(&self) -> Id {
        Id(self.key.in_scope(self.slot.identity(self.generation)))
    }

    fn position(&self, held: &CellTurn<'_>) -> Result<Key<()>, Error> {
        if !ptr::eq(self.slot, held.slot) || held.state.generation != Some(self.generation) {
            return Err(Error::Scope);
        }
        Ok(self.key)
    }
}

pub(super) struct Book {
    entries: GenerationTable<'static, (), Mark>,
    // Exclusive admission requires the sole occupied position. Shared
    // access can also be alone, so the mode cannot be inferred from count.
    exclusive: bool,
    // The exclusive maintenance exception is prepaid independently of
    // general access capacity, including a completely full general store.
    pub(super) exception:
        crate::utils::identity::treaty::LocalPosition<Option<care::usage::ReceiverId>>,
}

impl Book {
    pub(super) fn prepare(
        &mut self,
        range: ByteRange,
        rights: Rights,
        receiver: &'static Palm,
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
                Mark {
                    range,
                    rights,
                    owner: Owner::Palm { receiver, source },
                },
            )
            .expect("original reserved access position");
        Ok(key)
    }

    /// Preflight the exact access for a direct, exclusive acceptance.
    /// No separate preparation is published in this combined operation.
    pub(super) fn direct_position(&self, cell: CellId) -> Result<Id, Error> {
        if !self.entries.is_empty() {
            return Err(Error::Occupied);
        }
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(Id(key.in_scope(cell)))
    }

    /// All participants, including the persistent authorization edges, were
    /// preflighted under the same Turn before the first publication.
    pub(super) fn publish_direct(
        &mut self,
        id: Id,
        range: ByteRange,
        rights: Rights,
        consumer: Consumer,
    ) -> Key<()> {
        assert_eq!(self.direct_position(id.0.scope()), Ok(id));
        let key = id.0.local();
        self.entries.publish_next(
            key,
            Mark {
                range,
                rights,
                owner: Owner::Consumer(consumer),
            },
        );
        self.exclusive = true;
        key
    }

    pub(super) fn cancel(&mut self, key: Key<()>, receiver: &Palm) -> Result<(), Error> {
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        let original = match record.owner {
            Owner::Palm { receiver, .. } => receiver,
            Owner::Consumer(_) => return Err(Error::Scope),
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
        receiver: &Palm,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        self.entries
            .get(key)
            .ok_or(Error::Scope)?
            .check_palm(receiver, source, range, rights)
    }

    pub(super) fn accepted(&self, key: Key<()>, consumer: Consumer) -> Result<&Mark, Error> {
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        record.check_consumer(consumer)?;
        Ok(record)
    }

    pub(super) fn accept(
        &mut self,
        key: Key<()>,
        receiver: &Palm,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
        consumer: Consumer,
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

    pub(super) fn settle(&mut self, key: Key<()>) {
        let record = self.entries.get(key).expect("validated accepted access");
        assert!(matches!(record.owner, Owner::Consumer(_)));
        self.remove(key);
    }

    fn remove(&mut self, key: Key<()>) {
        self.entries.remove_settled(key).expect("validated access");
        self.exclusive = false;
    }

    pub(super) fn general_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.exception.state.is_none() && self.general_empty()
    }
}
