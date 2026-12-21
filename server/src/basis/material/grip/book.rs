//! The Cell owns the access terms and the current endpoint of each registration.
//! Only this book can hand a Palm's registration to its consumer or free its position.

use super::{Consumer, Id, Palm};
use crate::basis::material::{
    ByteRange, CellId, CellPermit, Error, GenerationTable, Key, ReserveError, Rights, fmt, ptr,
};
use crate::basis::pend::HoldingAccess;
use crate::utils::identity::treaty::TableStorage;

#[derive(Clone, Copy)]
pub(super) enum Owner {
    Palm {
        receiver: &'static Palm,
        source: HoldingAccess<CellPermit>,
    },
    Consumer(Consumer),
}

impl fmt::Debug for Owner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Palm { receiver, source } => formatter
                .debug_tuple("Palm")
                .field(&ptr::from_ref(receiver))
                .field(&source.pend_id())
                .finish(),
            Self::Consumer(consumer) => formatter.debug_tuple("Consumer").field(&consumer).finish(),
        }
    }
}

/// Its identity comes from the enclosing Cell and the original table entry.
#[derive(Debug)]
pub struct Mark {
    pub(super) range: ByteRange,
    pub(super) rights: Rights,
    owner: Owner,
}

impl Mark {
    fn check_consumer(&self, consumer: Consumer) -> Result<(), Error> {
        match self.owner {
            Owner::Consumer(original) if original == consumer => Ok(()),
            Owner::Consumer(_) => Err(Error::Scope),
            _ => Err(Error::Access),
        }
    }

    fn check_palm(
        &self,
        receiver: &Palm,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        let Owner::Palm {
            receiver: original_receiver,
            source: original_source,
        } = self.owner
        else {
            return Err(Error::Access);
        };
        if !ptr::eq(receiver, original_receiver)
            || source != original_source
            || self.range != range
            || self.rights != rights
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

/// Explicitly supplied general Cell access metadata, not data-page storage.
/// It stays with the stable Cell position across instance reuse.
pub type Pool<const N: usize> = TableStorage<Mark, N>;

pub(in crate::basis::material) struct Book {
    entries: GenerationTable<'static, (), Mark>,
    // Exclusive admission requires the sole occupied position. Shared
    // access can also be alone, so the mode cannot be inferred from count.
    exclusive: bool,
}

impl Book {
    pub(in crate::basis::material) fn new<const CAPACITY: usize>(
        storage: &'static mut Pool<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let entries = storage.table(()).map_err(|_| Error::Capacity)?;
        Ok(Self {
            entries,
            exclusive: false,
        })
    }

    pub(in crate::basis::material) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    pub(super) fn owner_at(&self, index: usize) -> Option<(Key<()>, &Owner)> {
        self.entries
            .published_at(index)
            .map(|(key, mark)| (key, &mark.owner))
    }

    pub(super) fn preparation(
        &self,
        key: Key<()>,
        palm: &Palm,
    ) -> Result<(HoldingAccess<CellPermit>, ByteRange, Rights), Error> {
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        match record.owner {
            Owner::Palm { receiver, source } if ptr::eq(receiver, palm) => {
                Ok((source, record.range, record.rights))
            }
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn is_exclusive(&self) -> bool {
        self.exclusive
    }

    pub(super) fn narrow(&mut self, key: Key<()>) -> Result<(), Error> {
        if self.exclusive {
            return Err(Error::Access);
        }
        let record = self.entries.get_mut(key).ok_or(Error::Scope)?;
        if !matches!(record.rights, Rights::READ_WRITE | Rights::READ_EXECUTE) {
            return Err(Error::Access);
        }
        record.rights = Rights::READ;
        Ok(())
    }

    pub(in crate::basis::material) fn prepare(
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
    pub(in crate::basis::material) fn direct_position(&self, cell: CellId) -> Result<Id, Error> {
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
    pub(in crate::basis::material) fn publish_direct(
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

    pub(in crate::basis::material) fn cancel(
        &mut self,
        key: Key<()>,
        receiver: &Palm,
    ) -> Result<(), Error> {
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

    pub(super) fn check_prepared(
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

    pub(in crate::basis::material) fn accepted(
        &self,
        key: Key<()>,
        consumer: Consumer,
    ) -> Result<&Mark, Error> {
        let record = self.entries.get(key).ok_or(Error::Scope)?;
        record.check_consumer(consumer)?;
        Ok(record)
    }

    pub(in crate::basis::material) fn accept(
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
        let record = self.entries.get_mut(key).ok_or(Error::Scope)?;
        record.check_palm(receiver, source, range, rights)?;
        record.owner = Owner::Consumer(consumer);
        if exclusive {
            self.exclusive = true;
        }
        Ok(())
    }

    pub(in crate::basis::material) fn settle(&mut self, key: Key<()>) {
        let record = self.entries.get(key).expect("validated accepted access");
        assert!(matches!(record.owner, Owner::Consumer(_)));
        self.remove(key);
    }

    fn remove(&mut self, key: Key<()>) {
        self.entries.remove_settled(key).expect("validated access");
        self.exclusive = false;
    }

    pub(in crate::basis::material) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
