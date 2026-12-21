//! Ordinary local Span reservation and settlement, under the owning Nest Turn.

use limen_treaty::model::{NestAddress, NestRange};

use crate::{
    basis::pend::{RegisteredUse, Registration},
    lane::{Insertion, Ranged, RegionStorage},
    utils::{
        identity::treaty::{Key, Slot},
        sync::treaty::TurnAccess,
    },
};

use super::{Error, MemoId, NestId, NestLocator, Phase, State};
use crate::basis::nest::suffix;

pub type SpanId = super::identity::EntryId<Span>;

impl SpanId {
    pub(in crate::basis) fn names_storage(self, storage: &super::NestStorage) -> bool {
        self.nest().names_storage(storage)
    }
}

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

pub struct Span {
    // Fixed at publication. A required source stays required after withdrawal.
    // Its slot can be reused, so only a matching Bond establishes liveness.
    source: Option<Slot>,
    memo_after: NestAddress,
    range: NestRange,
    map_start: NestAddress,
    // The owning Nest serializes this local gate. Shared authorization
    // dependencies are registered separately against the actual source Pend.
    phase: SpanPhase,
    authorization: Option<RegisteredUse>,
}

impl Span {
    fn mappable(&self) -> NestRange {
        suffix(self.range, self.map_start).expect("admitted suffix")
    }

    pub(super) fn is_stack_payload(&self, range: NestRange) -> bool {
        self.phase == SpanPhase::Open
            && self.map_start == range.start()
            && self.range.end() == range.end()
            && self
                .range
                .start()
                .get()
                .checked_add(metal::memory::mmu::internal::PAGE_BYTES)
                == Some(range.start().get())
    }
}

impl Ranged for Span {
    type Coordinate = NestAddress;

    fn range(&self) -> NestRange {
        self.range
    }
}

pub type SpanStorage<const N: usize> = RegionStorage<Span, N>;

impl State {
    pub(crate) fn check_reservation(&self, range: NestRange) -> Result<(), Error> {
        if self
            .entry
            .state
            .as_ref()
            .is_some_and(|parent| !parent.layout.covers(range))
        {
            return Err(Error::Scope);
        }
        // Reservations own logical coordinates, not native effects. A retained
        // exclusion is checked when a new effect is admitted.
        if self.memos.conflict(range).is_some() {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn prepare_span(
        &self,
        nest: NestId,
        range: NestRange,
        map_start: NestAddress,
    ) -> Result<(Insertion<NestAddress>, SpanId), Error> {
        if self.nest(nest)?.phase != Phase::Living {
            return Err(Error::Shut);
        }
        self.check_reservation(range)?;
        if suffix(range, map_start).is_none() {
            return Err(Error::Scope);
        }
        let position = self.spans.position(range).map_err(|_| Error::Conflict)?;
        let id = self.next_region(nest, &self.spans)?;
        Ok((position, id))
    }

    pub(super) fn publish_span(
        &mut self,
        position: Insertion<NestAddress>,
        id: SpanId,
        map_start: NestAddress,
        authorization: Option<RegisteredUse>,
        source: Option<Slot>,
    ) {
        let range = position.range();
        let span = Span {
            source,
            memo_after: range.start(),
            range,
            map_start,
            phase: SpanPhase::Open,
            authorization,
        };
        let key = self.local_region(id).expect("original Nest");
        self.spans.publish(key, position, span);
    }

    /// The original root keeps any guard in the reservation while the
    /// suffix alone admits a mapping. No wider intermediate state escapes.
    pub(crate) fn reserve_span(
        &mut self,
        nest: NestId,
        range: NestRange,
        payload: Option<NestAddress>,
    ) -> Result<SpanId, Error> {
        let start = payload.unwrap_or(range.start());
        let (position, id) = self.prepare_span(nest, range, start)?;
        self.publish_span(position, id, start, None, None);
        Ok(id)
    }

    fn span(&self, id: SpanId) -> Result<&Span, Error> {
        self.spans.get(self.local_region(id)?).ok_or(Error::Gone)
    }

    fn span_mut(&mut self, id: SpanId) -> Result<&mut Span, Error> {
        self.spans
            .get_mut(self.local_region(id)?)
            .ok_or(Error::Gone)
    }

    pub(crate) fn span_observation(&self, id: SpanId) -> Result<SpanObservation, Error> {
        let span = self.span(id)?;
        Ok(SpanObservation {
            range: span.range,
            phase: span.phase,
            mappable: span.mappable(),
        })
    }

    pub(crate) fn span_authorization(&self, id: SpanId) -> Result<Option<Registration>, Error> {
        Ok(self
            .span(id)?
            .authorization
            .as_ref()
            .map(RegisteredUse::locator))
    }

    pub(in crate::basis::mapping) fn span_at(
        &self,
        nest: NestId,
        address: NestAddress,
    ) -> Option<SpanId> {
        self.nest(nest).ok()?;
        self.spans
            .containing(address)
            .map(|(key, _)| SpanId::at(nest, key))
    }

    pub(super) fn span_source(&self, id: SpanId) -> Result<Option<Slot>, Error> {
        Ok(self.span(id)?.source)
    }

    pub(super) fn requires_source(&self, id: SpanId) -> Result<bool, Error> {
        Ok(self.span_source(id)?.is_some())
    }

    pub(crate) fn check_map(&self, id: SpanId, range: NestRange) -> Result<(), Error> {
        let span = self.span(id)?;
        if span.phase != SpanPhase::Open {
            return Err(Error::Shut);
        }
        if !span.mappable().covers(range) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(crate) fn close_span(&mut self, id: SpanId) -> Result<(), Error> {
        let span = self.span_mut(id)?;
        if span.phase == SpanPhase::Open {
            span.phase = SpanPhase::Shutting;
        }
        Ok(())
    }

    pub(super) fn removable_span(&self, id: SpanId) -> Result<Key<()>, Error> {
        let key = self.local_region(id)?;
        let span = self.spans.get(key).ok_or(Error::Gone)?;
        if span.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.has_recovery_source(id) || self.memos.conflict(span.range).is_some() {
            return Err(Error::Busy);
        }
        Ok(key)
    }

    /// No Memo can straddle the reservation. Its own walk must pass a
    /// blocked first mapping even if other Spans are draining concurrently.
    pub(super) fn next_span_memo(&mut self, id: SpanId) -> Result<Option<MemoId>, Error> {
        let key = self.local_region(id)?;
        let span = self.spans.get_mut(key).ok_or(Error::Gone)?;
        let next = self
            .memos
            .next_after(&mut span.memo_after, Some(span.range));
        Ok(next.map(|(key, _)| MemoId::at(id.nest(), key)))
    }

    pub(crate) fn revoked_span_memo(
        &mut self,
        nest: NestId,
        id: SpanId,
    ) -> Result<Option<MemoId>, Error> {
        self.nest(nest)?;
        if self.span(id)?.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        self.next_span_memo(id)
    }

    pub(crate) fn next_retiring_span(
        &mut self,
        nest: NestId,
    ) -> Option<(SpanId, SpanPhase, NestRange)> {
        self.nest(nest).ok()?;
        let (key, span) = self.spans.next_after(&mut self.span_after, None)?;
        Some((SpanId::at(nest, key), span.phase, span.range))
    }
}

impl NestLocator<'_> {
    /// Revalidate the actual reservation and both address layers before
    /// unregistering. Nothing can rebind either endpoint in this Turn.
    pub(crate) fn settle_span(
        self,
        held: &mut TurnAccess<'_>,
        id: SpanId,
        authorization: Option<Registration>,
    ) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest");
        if self.id() != id.nest() {
            return Err(Error::Gone);
        }
        let key = state.removable_span(id)?;
        if state.span_authorization(id)? != authorization {
            return Err(Error::Gone);
        }
        if let Some(original) = authorization {
            original.check_retirement(held).map_err(Error::Pend)?;
        }
        let span = held
            .access(self.state())
            .expect("original Nest")
            .spans
            .remove(key);
        if let Some(owner) = span.authorization {
            owner.release(held);
        }
        Ok(())
    }
}

impl super::NestStorage {
    pub fn observe_span(&self, id: SpanId) -> Result<SpanObservation, Error> {
        self.state.acquire(|state| state.span_observation(id))?
    }

    pub fn begin_release_span(&self, id: SpanId) -> Result<(), Error> {
        self.state.acquire(|state| state.close_span(id))?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/mapping/span.rs"]
pub(super) mod tests;
