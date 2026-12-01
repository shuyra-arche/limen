//! Ordinary local Span reservation and settlement, under the owning Nest Turn.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{InternalAddress, InternalRange};

use crate::{
    basis::pend::{LeafAuthorization, Registration},
    metal::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
    },
};

use super::{Error, NestId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanId(pub(super) Key<NestId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpanPhase {
    Open,
    Shutting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanObservation {
    pub range: InternalRange,
    pub phase: SpanPhase,
}

struct Span {
    recoverable: bool,
    mapping_cursor: usize,
    id: SpanId,
    range: InternalRange,
    phase: SpanPhase,
    root: LeafAuthorization<SpanId>,
    authorization: Option<Registration>,
}

pub struct SpanStorage<const CAPACITY: usize> {
    entries: [Entry<Span>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> SpanStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for SpanStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct SpanIndex {
    retirement_after: InternalAddress,
    scope: usize,
    entries: GenerationTable<'static, usize, Span>,
    tree: Tree,
}

impl SpanIndex {
    pub(super) fn new<const CAPACITY: usize>(
        storage: &'static mut SpanStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let scope = ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            retirement_after: InternalAddress::new(0),
            scope,
            entries,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(super) fn position(&self, range: InternalRange) -> Result<Insertion, Error> {
        self.tree
            .prepare(|slot| {
                let (_, span) = self
                    .entries
                    .published_at(slot.index())
                    .expect("original Span index member");
                if range.end() <= span.range.start() {
                    Ordering::Less
                } else if range.start() >= span.range.end() {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .map_err(|_| Error::Conflict)
    }

    pub(super) fn prepare(
        &self,
        nest: NestId,
        range: InternalRange,
    ) -> Result<(Insertion, SpanId), Error> {
        let position = self.position(range)?;
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        let id = SpanId(Key::new(nest, key.slot(), key.generation()));
        Ok((position, id))
    }

    pub(super) fn publish(
        &mut self,
        position: Insertion,
        id: SpanId,
        range: InternalRange,
        authorization: Option<Registration>,
    ) {
        let reservation = self.entries.reserve().expect("preflighted Span");
        let key = reservation.key();
        assert_eq!(id.0.slot(), key.slot());
        assert_eq!(id.0.generation(), key.generation());
        let span = Span {
            recoverable: false,
            mapping_cursor: 0,
            id,
            range,
            phase: SpanPhase::Open,
            root: LeafAuthorization::held(id),
            authorization,
        };
        assert!(self.entries.publish(reservation, span).is_ok());
        self.tree.insert(key.slot(), position);
    }

    pub(super) fn reserve(&mut self, nest: NestId, range: InternalRange) -> Result<SpanId, Error> {
        let (position, id) = self.prepare(nest, range)?;
        self.publish(position, id, range, None);
        Ok(id)
    }

    fn key(&self, id: SpanId) -> Key<usize> {
        Key::new(self.scope, id.0.slot(), id.0.generation())
    }

    fn original(&mut self, id: SpanId) -> Result<&mut Span, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|span| span.id == id)
            .ok_or(Error::Gone)
    }

    pub(super) fn observe(&mut self, id: SpanId) -> Result<SpanObservation, Error> {
        let span = self.original(id)?;
        Ok(SpanObservation {
            range: span.range,
            phase: span.phase,
        })
    }

    pub(super) fn authorization(&mut self, id: SpanId) -> Result<Option<Registration>, Error> {
        Ok(self.original(id)?.authorization)
    }

    pub(super) fn is_recoverable(&mut self, id: SpanId) -> Result<bool, Error> {
        Ok(self.original(id)?.recoverable)
    }
    pub(super) fn mark_recoverable(&mut self, id: SpanId) {
        self.original(id).expect("new Span").recoverable = true;
    }

    pub(super) fn check_map(&mut self, id: SpanId, range: InternalRange) -> Result<(), Error> {
        let span = self.original(id)?;
        if span.phase != SpanPhase::Open || span.root.resolve().ok() != Some(id) {
            return Err(Error::Shut);
        }
        if !span.range.covers(range) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(super) fn close(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.original(id)?;
        if span.phase == SpanPhase::Open {
            assert_eq!(span.root.resolve().expect("original open root"), id);
            span.root.shut();
            span.phase = SpanPhase::Shutting;
        }
        Ok(())
    }

    pub(super) fn settle(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.original(id)?;
        if span.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        let original = span.root.consume().expect("original root holding");
        assert_eq!(original, id);
        let key = self.key(id);
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original indexed Span");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached Span");
        self.entries.release(reclamation).expect("settled Span");
        Ok(())
    }

    pub(super) fn next_mapping_slot(
        &mut self,
        id: SpanId,
        capacity: usize,
    ) -> Result<usize, Error> {
        let span = self.original(id)?;
        let slot = span.mapping_cursor;
        span.mapping_cursor = (slot + 1) % capacity;
        Ok(slot)
    }

    pub(super) fn next_retirement(&mut self) -> Option<(SpanId, SpanPhase, InternalRange)> {
        let slot = self
            .tree
            .lower_bound(|slot| {
                let (_, span) = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Span");
                self.retirement_after.cmp(&span.range.start())
            })
            .or_else(|| self.tree.first())?;
        let (_, span) = self
            .entries
            .published_at(slot.index())
            .expect("indexed Span");
        self.retirement_after = span.range.end();
        Some((span.id, span.phase, span.range))
    }
}
