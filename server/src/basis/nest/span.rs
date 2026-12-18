//! Ordinary local Span reservation and settlement, under the owning Nest Turn.

use limen_treaty::model::{NestAddress, NestRange};

use crate::{
    basis::pend::{RegisteredUse, Registration},
    utils::{
        identity::treaty::{Key, Outcome, Slot},
        index::space::{Insertion, Ranged, RegionStorage},
        sync::treaty::TurnAccess,
    },
};

use super::{Error, MemoId, NestId, NestLocator, Phase, State};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpanId(pub(crate) Key<NestId>);

impl SpanId {
    pub(in crate::basis) fn names_storage(self, storage: &super::NestStorage) -> bool {
        self.0.scope().names_storage(storage)
    }

    pub(in crate::basis) fn use_target(self) -> crate::basis::pend::UseTarget {
        NestId::use_target::<Self>(self.0)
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
    // A withdrawn source cannot turn its reservation into an ordinary Span.
    // The last outcome stays with this Span until the reservation leaves.
    source: Outcome<Slot, ()>,
    memo_after: NestAddress,
    range: NestRange,
    map_start: NestAddress,
    // The owning Nest serializes this local gate. Shared authorization
    // dependencies are registered separately against the actual source Pend.
    phase: SpanPhase,
    authorization: Option<RegisteredUse>,
}

impl Span {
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
        if map_start < range.start() || map_start >= range.end() {
            return Err(Error::Scope);
        }
        let position = self.spans.position(range).map_err(|_| Error::Conflict)?;
        let id = SpanId(self.next_region(nest, self.spans.records())?);
        Ok((position, id))
    }

    pub(super) fn publish_span(
        &mut self,
        position: Insertion<NestAddress>,
        id: SpanId,
        map_start: NestAddress,
        authorization: Option<RegisteredUse>,
    ) {
        let range = position.range();
        let span = Span {
            source: Outcome::Vacant,
            memo_after: range.start(),
            range,
            map_start,
            phase: SpanPhase::Open,
            authorization,
        };
        let key = self.local_region(id.0).expect("original Nest");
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
        self.publish_span(position, id, start, None);
        Ok(id)
    }

    fn span(&self, id: SpanId) -> Result<&Span, Error> {
        self.spans
            .records()
            .get(self.local_region(id.0)?)
            .ok_or(Error::Gone)
    }

    fn span_mut(&mut self, id: SpanId) -> Result<&mut Span, Error> {
        self.spans
            .get_mut(self.local_region(id.0)?)
            .ok_or(Error::Gone)
    }

    pub(crate) fn span_observation(&self, id: SpanId) -> Result<SpanObservation, Error> {
        let span = self.span(id)?;
        Ok(SpanObservation {
            range: span.range,
            phase: span.phase,
            mappable: NestRange::new(span.map_start, span.range.end()).expect("admitted suffix"),
        })
    }

    pub(crate) fn span_authorization(&self, id: SpanId) -> Result<Option<Registration>, Error> {
        Ok(self
            .span(id)?
            .authorization
            .as_ref()
            .map(RegisteredUse::locator))
    }

    pub(in crate::basis::nest) fn span_at(
        &self,
        nest: NestId,
        address: NestAddress,
    ) -> Option<SpanId> {
        self.nest(nest).ok()?;
        self.spans
            .containing(address)
            .map(|(key, _)| SpanId(key.in_scope(nest)))
    }

    pub(super) fn bound_source(&self, id: SpanId) -> Result<Slot, Error> {
        self.span(id)?.source.pending().copied().ok_or(Error::Shut)
    }

    pub(super) fn recoverable_span(&self, id: SpanId) -> Result<bool, Error> {
        Ok(self.span(id)?.source.use_result().is_some())
    }

    pub(in crate::basis::nest) fn bind_source(&mut self, id: SpanId, position: Slot) {
        let span = self.span_mut(id).expect("new Span");
        assert!(matches!(span.source, Outcome::Vacant));
        span.source = Outcome::Pending(position);
    }

    pub(in crate::basis::nest) fn withdraw_source(&mut self, id: SpanId, position: Slot) {
        let span = self.span_mut(id).expect("original Span");
        assert_eq!(span.source.pending(), Some(&position));
        span.source.resolve(());
    }

    pub(crate) fn check_map(&self, id: SpanId, range: NestRange) -> Result<(), Error> {
        let span = self.span(id)?;
        if span.phase != SpanPhase::Open {
            return Err(Error::Shut);
        }
        if range.start() < span.map_start || !span.range.covers(range) {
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
        let key = self.local_region(id.0)?;
        let span = self.spans.records().get(key).ok_or(Error::Gone)?;
        if span.phase != SpanPhase::Shutting {
            return Err(Error::State);
        }
        if span.source.pending().is_some() || self.memos.conflict(span.range).is_some() {
            return Err(Error::Busy);
        }
        Ok(key)
    }

    /// No Memo can straddle the reservation. Its own walk must pass a
    /// blocked first mapping even if other Spans are draining concurrently.
    pub(super) fn next_span_memo(&mut self, id: SpanId) -> Result<Option<MemoId>, Error> {
        let key = self.local_region(id.0)?;
        let span = self.spans.get_mut(key).ok_or(Error::Gone)?;
        let next = self
            .memos
            .next_after(&mut span.memo_after, Some(span.range));
        Ok(next.map(|(key, _)| MemoId(key.in_scope(id.0.scope()))))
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
        Some((SpanId(key.in_scope(nest)), span.phase, span.range))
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
        if self.id() != id.0.scope() {
            return Err(Error::Gone);
        }
        let key = state.removable_span(id)?;
        if state.span_authorization(id)? != authorization {
            return Err(Error::Gone);
        }
        if let Some(original) = authorization {
            original.unregister(held).map_err(Error::Pend)?;
        }
        held.access(self.state())
            .expect("original Nest")
            .spans
            .remove(key);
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
#[path = "../../../tests/basis/nest/span.rs"]
mod tests;
