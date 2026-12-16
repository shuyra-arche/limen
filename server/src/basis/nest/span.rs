//! Ordinary local Span reservation and settlement, under the owning Nest Turn.

use core::{cmp::Ordering, ptr};

use limen_treaty::model::{NestAddress, NestRange};

use crate::{
    basis::pend::{RegisteredUse, Registration},
    utils::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
    },
};

use super::{Error, NestId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanId(pub(crate) Key<NestId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpanPhase {
    Open,
    Shutting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanObservation {
    pub range: NestRange,
    pub phase: SpanPhase,
    /// Only this suffix of the reservation may acquire a Memo.
    pub mappable: NestRange,
}

#[derive(Clone, Copy)]
pub(in crate::basis::nest) enum Source {
    Plain,
    Bound(usize),
    Withdrawn,
}

struct Span {
    source: Source,
    memo_cursor: usize,
    id: SpanId,
    range: NestRange,
    map_start: NestAddress,
    // The owning Nest serializes this local gate. Shared authorization
    // dependencies are registered separately against the actual source Pend.
    phase: SpanPhase,
    authorization: Option<RegisteredUse>,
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

pub(crate) struct SpanIndex {
    retirement_after: NestAddress,
    scope: usize,
    entries: GenerationTable<'static, usize, Span>,
    tree: Tree,
}

impl SpanIndex {
    pub(crate) fn new<const CAPACITY: usize>(
        storage: &'static mut SpanStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        let scope = ptr::from_ref(storage).addr();
        let entries =
            GenerationTable::new(scope, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            retirement_after: NestAddress::new(0),
            scope,
            entries,
            tree: Tree::new(&mut storage.links),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(crate) fn position(&self, range: NestRange) -> Result<Insertion, Error> {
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

    pub(crate) fn prepare(
        &self,
        nest: NestId,
        range: NestRange,
    ) -> Result<(Insertion, SpanId), Error> {
        let position = self.position(range)?;
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        let id = SpanId(Key::new(nest, key.slot(), key.generation()));
        Ok((position, id))
    }

    pub(crate) fn publish(
        &mut self,
        position: Insertion,
        id: SpanId,
        range: NestRange,
        authorization: Option<RegisteredUse>,
    ) {
        let reservation = self.entries.reserve().expect("preflighted Span");
        let key = reservation.key();
        assert_eq!(id.0.slot(), key.slot());
        assert_eq!(id.0.generation(), key.generation());
        let span = Span {
            source: Source::Plain,
            memo_cursor: 0,
            id,
            range,
            map_start: range.start(),
            phase: SpanPhase::Open,
            authorization,
        };
        assert!(self.entries.publish(reservation, span).is_ok());
        self.tree.insert(key.slot(), position);
    }

    pub(crate) fn reserve(&mut self, nest: NestId, range: NestRange) -> Result<SpanId, Error> {
        let (position, id) = self.prepare(nest, range)?;
        self.publish(position, id, range, None);
        Ok(id)
    }

    /// The owning Turn covers both reservation and restriction. No wider
    /// memo authority or intermediate observation escapes.
    pub(super) fn reserve_suffix(
        &mut self,
        nest: NestId,
        range: NestRange,
        start: NestAddress,
    ) -> Result<SpanId, Error> {
        if start < range.start() || start >= range.end() {
            return Err(Error::Scope);
        }
        let id = self.reserve(nest, range)?;
        self.original_mut(id).expect("new reservation").map_start = start;
        Ok(id)
    }

    pub(super) fn conflict(&self, range: NestRange) -> Option<NestRange> {
        let slot = self.tree.find(|slot| {
            let (_, span) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Span");
            super::memo::compare(range, span.range)
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Span")
                .1
                .range,
        )
    }

    fn key(&self, id: SpanId) -> Key<usize> {
        Key::new(self.scope, id.0.slot(), id.0.generation())
    }

    fn original(&self, id: SpanId) -> Result<&Span, Error> {
        let key = self.key(id);
        self.entries
            .get(key)
            .filter(|span| span.id == id)
            .ok_or(Error::Gone)
    }

    fn original_mut(&mut self, id: SpanId) -> Result<&mut Span, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|span| span.id == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn observe(&self, id: SpanId) -> Result<SpanObservation, Error> {
        let span = self.original(id)?;
        Ok(SpanObservation {
            range: span.range,
            phase: span.phase,
            mappable: NestRange::new(span.map_start, span.range.end()).expect("admitted suffix"),
        })
    }

    pub(crate) fn authorization(&self, id: SpanId) -> Result<Option<Registration>, Error> {
        Ok(self
            .original(id)?
            .authorization
            .as_ref()
            .map(RegisteredUse::locator))
    }

    pub(in crate::basis::nest) fn containing(&self, address: NestAddress) -> Option<SpanId> {
        let slot = self.tree.find(|slot| {
            let (_, span) = self
                .entries
                .published_at(slot.index())
                .expect("original Span index member");
            if address < span.range.start() {
                Ordering::Less
            } else if address >= span.range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("original Span index member")
                .1
                .id,
        )
    }

    pub(in crate::basis::nest) fn source(&self, id: SpanId) -> Result<Source, Error> {
        Ok(self.original(id)?.source)
    }

    pub(crate) fn is_recoverable(&self, id: SpanId) -> Result<bool, Error> {
        Ok(!matches!(self.source(id)?, Source::Plain))
    }

    pub(in crate::basis::nest) fn bind_source(&mut self, id: SpanId, position: usize) {
        let span = self.original_mut(id).expect("new Span");
        assert!(matches!(span.source, Source::Plain));
        span.source = Source::Bound(position);
    }

    pub(in crate::basis::nest) fn withdraw_source(&mut self, id: SpanId, position: usize) {
        let span = self.original_mut(id).expect("original Span");
        assert!(matches!(span.source, Source::Bound(at) if at == position));
        span.source = Source::Withdrawn;
    }

    pub(crate) fn check_map(&self, id: SpanId, range: NestRange) -> Result<(), Error> {
        let span = self.original(id)?;
        if span.phase != SpanPhase::Open {
            return Err(Error::Shut);
        }
        if range.start() < span.map_start || !span.range.covers(range) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(crate) fn close(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.original_mut(id)?;
        if span.phase == SpanPhase::Open {
            span.phase = SpanPhase::Shutting;
        }
        Ok(())
    }

    pub(crate) fn settle(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.original_mut(id)?;
        if span.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        if matches!(span.source, Source::Bound(_)) {
            return Err(Error::Busy);
        }
        let key = self.key(id);
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original indexed Span");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached Span");
        self.entries.release(reclamation).expect("settled Span");
        Ok(())
    }

    pub(crate) fn next_memo_slot(&mut self, id: SpanId, capacity: usize) -> Result<usize, Error> {
        let span = self.original_mut(id)?;
        let slot = span.memo_cursor;
        span.memo_cursor = (slot + 1) % capacity;
        Ok(slot)
    }

    pub(crate) fn next_retirement(&mut self) -> Option<(SpanId, SpanPhase, NestRange)> {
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

impl super::NestStorage {
    pub fn observe_span(&self, id: SpanId) -> Result<SpanObservation, Error> {
        self.state
            .acquire(|state| state.address.spans.observe(id))?
    }

    pub fn begin_release_span(&self, id: SpanId) -> Result<(), Error> {
        self.state.acquire(|state| state.address.spans.close(id))?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/span.rs"]
mod tests;
