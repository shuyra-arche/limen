//! Ordinary local Span reservation and settlement, under the owning Nest Turn.

use limen_treaty::model::{NestAddress, NestRange};

use crate::{
    basis::pend::{RegisteredUse, Registration},
    utils::{
        identity::treaty::Key,
        index::{Insertion, space::Ranged},
    },
};

use super::{
    Error, NestId,
    region::{Region, RegionStorage, Regions},
};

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

impl Region for Span {
    fn key(&self) -> Key<NestId> {
        self.id.0
    }
}

impl Ranged for Span {
    type Coordinate = NestAddress;

    fn range(&self) -> NestRange {
        self.range
    }
}

pub struct SpanStorage<const N: usize>(RegionStorage<Span, N>);

impl<const N: usize> SpanStorage<N> {
    pub const fn new() -> Self {
        Self(RegionStorage::new())
    }
}

impl<const N: usize> Default for SpanStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct SpanIndex {
    regions: Regions<Span>,
}

impl SpanIndex {
    pub(super) fn new<const N: usize>(storage: &'static mut SpanStorage<N>) -> Result<Self, Error> {
        Ok(Self {
            regions: Regions::new(&mut storage.0)?,
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    pub(super) fn position(&self, range: NestRange) -> Result<Insertion, Error> {
        self.regions.position(range)
    }

    pub(crate) fn prepare(
        &self,
        nest: NestId,
        range: NestRange,
    ) -> Result<(Insertion, SpanId), Error> {
        let position = self.position(range)?;
        let id = SpanId(self.regions.next_key(nest)?);
        Ok((position, id))
    }

    pub(crate) fn publish(
        &mut self,
        position: Insertion,
        id: SpanId,
        range: NestRange,
        authorization: Option<RegisteredUse>,
    ) {
        let span = Span {
            source: Source::Plain,
            memo_cursor: 0,
            id,
            range,
            map_start: range.start(),
            phase: SpanPhase::Open,
            authorization,
        };
        self.regions.publish(position, span);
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
        self.regions.conflict(range)
    }

    fn original(&self, id: SpanId) -> Result<&Span, Error> {
        self.regions.original(id.0)
    }

    fn original_mut(&mut self, id: SpanId) -> Result<&mut Span, Error> {
        self.regions.original_mut(id.0)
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
        self.regions.containing(address).map(|span| span.id)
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
        self.regions.remove(id.0);
        Ok(())
    }

    pub(crate) fn next_memo_slot(&mut self, id: SpanId, capacity: usize) -> Result<usize, Error> {
        let span = self.original_mut(id)?;
        let slot = span.memo_cursor;
        span.memo_cursor = (slot + 1) % capacity;
        Ok(slot)
    }

    pub(crate) fn next_retirement(&mut self) -> Option<(SpanId, SpanPhase, NestRange)> {
        let span = self.regions.next_retirement()?;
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
