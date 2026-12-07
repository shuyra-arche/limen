//! Address ownership and retirement of ordinary Mapping relations.

use super::super::{
    Error, MappingRetirement, Nest, NestId, NestManagement, Phase, ProjectionId, SpanId,
    projection::Projection,
};
use crate::{
    basis::{
        cell,
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    metal::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError},
        index::{Insertion, Link, Tree},
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::{cmp::Ordering, ptr};
use limen_treaty::model::{NestAddress, NestRange};

/// Additional source obligations held through the same Mapping publication.
pub(crate) trait MappingSource {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error>;
    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        region: cell::CellRegion,
    ) -> Result<(), Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingId(Key<NestId>);

impl MappingId {
    pub fn nest(self) -> NestId {
        self.0.scope()
    }
}

/// Address ownership selected by the caller for this Mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    Standalone,
    Reserved(SpanId),
}

impl From<SpanId> for Placement {
    fn from(span: SpanId) -> Self {
        Self::Reserved(span)
    }
}

impl super::super::State {
    /// Advance the bounded logical retirement cursor without exposing its storage.
    pub(crate) fn revoked_span_mapping(
        &mut self,
        nest: NestId,
        id: SpanId,
    ) -> Result<(bool, Option<MappingId>), Error> {
        self.record(nest)?;
        let span = self.address.spans.observe(id)?;
        if span.phase != super::super::SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.address.mappings.first_in(id, span.range).is_none() {
            return Ok((false, None));
        }
        let slot = self
            .address
            .spans
            .next_mapping_slot(id, self.address.mappings.entries.capacity())?;
        let next = self
            .address
            .mappings
            .entries
            .published_at(slot)
            .and_then(|(_, mapping)| {
                (mapping.placement == Placement::Reserved(id)).then_some(mapping.id)
            });
        Ok((true, next))
    }

    pub(crate) fn mapping_at(&self, address: NestAddress) -> Option<MappingId> {
        self.address.mappings.at(address).map(|mapping| mapping.id)
    }

    pub(crate) fn mapping_range(&mut self, id: MappingId) -> Result<NestRange, Error> {
        Ok(self.address.mappings.original(id)?.range)
    }

    pub(crate) fn mapping_position(
        &mut self,
        context: super::super::ContextId,
        placement: Placement,
        range: NestRange,
        recoverable: bool,
    ) -> Result<Insertion, Error> {
        if self.record(context.nest())?.phase == Phase::Draining
            || self.context_phase(context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        self.allows_new_effect(range)?;
        placement.check(self, context.nest(), range)?;
        if let Placement::Reserved(span) = placement
            && self.address.spans.is_recoverable(span)? != recoverable
        {
            return Err(Error::Scope);
        }
        self.address.mappings.position(range)
    }

    pub(crate) fn prepare_mapping(
        &self,
        context: super::super::ContextId,
    ) -> Result<ProjectionId, Error> {
        let mapping = self.address.mappings.prepare(context.nest())?;
        self.projection_index.prepare(mapping, context)
    }

    /// Publish the address and the first independently issued Projection under the same Nest Turn.
    pub(crate) fn publish_mapping(
        &mut self,
        position: Insertion,
        id: ProjectionId,
        placement: Placement,
        range: NestRange,
        target: cell::CellRegion,
        projection: Projection,
        span: Option<crate::basis::pend::RegisteredUse>,
    ) {
        self.address.mappings.publish(
            position,
            Mapping {
                id: id.mapping(),
                target,
                placement,
                range,
                projection_head: None,
                views: MappingViews::first(),
                retirement: None,
            },
        );
        self.link_first_projection(id, projection, span);
    }
}

impl Placement {
    pub(crate) fn check(
        self,
        state: &mut super::super::State,
        nest: NestId,
        range: NestRange,
    ) -> Result<(), Error> {
        let parent = state.record(nest)?;
        if parent.phase != Phase::Open
            && !(parent.phase == Phase::Shutting
                && parent.domain.is_none()
                && matches!(self, Self::Reserved(_)))
        {
            return Err(Error::Shut);
        }
        match self {
            Self::Reserved(span) => state.address.spans.check_map(span, range),
            Self::Standalone => {
                if state.record(nest)?.phase != Phase::Open {
                    return Err(Error::Shut);
                }
                if state
                    .record(nest)?
                    .domain
                    .is_some_and(|domain| !domain.covers(range))
                {
                    return Err(Error::Scope);
                }
                state.address.spans.position(range).map(|_| ())
            }
        }
    }
}

/// The relation retained by the address owner from Map through settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingObservation {
    pub id: MappingId,
    pub placement: Placement,
    pub range: NestRange,
    pub target: cell::CellRegion,
}

pub(crate) struct Mapping {
    pub(crate) target: cell::CellRegion,
    pub(in crate::basis::nest) projection_head: Option<ProjectionId>,
    pub(in crate::basis::nest) views: MappingViews,
    id: MappingId,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    pub(crate) retirement: Option<&'static MappingRetirement>,
}

/// K counts views outside Removing; R counts every unsettled view.
/// Explicit closure is independent: a closed Mapping may still have K > 0.
pub(in crate::basis::nest) struct MappingViews {
    explicitly_closed: bool,
    not_removing: usize,
    retained: usize,
}

/// A read-only projection of closure and the two exact view counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis::nest) enum MemoPhase {
    Open,
    Closing,
    Retiring,
    Settled,
}

impl MappingViews {
    /// A new Memo is only established together with its first View.
    pub(in crate::basis::nest) const fn first() -> Self {
        Self {
            explicitly_closed: false,
            not_removing: 1,
            retained: 1,
        }
    }

    pub(in crate::basis::nest) fn counts(&self) -> (usize, usize) {
        (self.not_removing, self.retained)
    }

    pub(in crate::basis::nest) fn phase(&self) -> MemoPhase {
        debug_assert!(self.not_removing <= self.retained);
        match (self.not_removing, self.retained, self.explicitly_closed) {
            (_, 0, _) => MemoPhase::Settled,
            (0, _, _) => MemoPhase::Retiring,
            (_, _, true) => MemoPhase::Closing,
            _ => MemoPhase::Open,
        }
    }

    pub(in crate::basis::nest) fn close(&mut self) {
        self.explicitly_closed = true;
    }

    /// Add a further View, not a replacement for an emptied original Memo.
    pub(in crate::basis::nest) fn retain(&mut self) -> Result<(), Error> {
        if self.phase() != MemoPhase::Open {
            return Err(Error::Shut);
        }
        self.not_removing += 1;
        self.retained += 1;
        Ok(())
    }

    pub(in crate::basis::nest) fn begin_removal(&mut self) {
        assert!(self.not_removing > 0 && self.not_removing <= self.retained);
        self.not_removing -= 1;
    }

    pub(in crate::basis::nest) fn settle(&mut self) {
        assert!(
            self.retained > self.not_removing,
            "an original Removing view"
        );
        self.retained -= 1;
    }

    pub(in crate::basis::nest) fn admits_project(&self) -> bool {
        self.phase() == MemoPhase::Open
    }
}

impl Mapping {
    pub(crate) fn admits_project(&self) -> bool {
        self.views.admits_project()
    }

    pub(crate) fn relation(&self) -> MappingObservation {
        MappingObservation {
            id: self.id,
            placement: self.placement,
            range: self.range,
            target: self.target,
        }
    }
}

pub struct MappingStorage<const CAPACITY: usize> {
    entries: [Entry<Mapping>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> MappingStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for MappingStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

pub(in crate::basis::nest) struct MappingIndex {
    retirement_after: NestAddress,
    scope: usize,
    entries: GenerationTable<'static, usize, Mapping>,
    tree: Tree,
}

fn compare(range: NestRange, existing: NestRange) -> Ordering {
    if range.end() <= existing.start() {
        Ordering::Less
    } else if range.start() >= existing.end() {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

impl MappingIndex {
    pub(in crate::basis::nest) fn new<const CAPACITY: usize>(
        storage: &'static mut MappingStorage<CAPACITY>,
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

    pub(in crate::basis::nest) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(crate) fn close(&mut self, id: MappingId) -> Result<(), Error> {
        self.original(id)?.views.close();
        Ok(())
    }

    pub(crate) fn next_retirement(&mut self) -> Option<MappingId> {
        let slot = self
            .tree
            .lower_bound(|slot| {
                let (_, mapping) = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Mapping");
                self.retirement_after.cmp(&mapping.range.start())
            })
            .or_else(|| self.tree.first())?;
        let (_, mapping) = self
            .entries
            .published_at(slot.index())
            .expect("indexed Mapping");
        self.retirement_after = mapping.range.end();
        Some(mapping.id)
    }

    pub(crate) fn at(&self, address: NestAddress) -> Option<MappingObservation> {
        let slot = self.tree.find(|slot| {
            let (_, mapping) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Mapping");
            if address < mapping.range.start() {
                Ordering::Less
            } else if address >= mapping.range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Mapping")
                .1
                .relation(),
        )
    }

    pub(crate) fn first_in(&self, span: SpanId, range: NestRange) -> Option<MappingId> {
        let slot = self.tree.lower_bound(|slot| {
            let mapping = self
                .entries
                .published_at(slot.index())
                .expect("indexed Mapping")
                .1;
            range.start().cmp(&mapping.range.start())
        })?;
        let mapping = self
            .entries
            .published_at(slot.index())
            .expect("indexed Mapping")
            .1;
        (mapping.placement == Placement::Reserved(span) && range.covers(mapping.range))
            .then_some(mapping.id)
    }

    fn position(&self, range: NestRange) -> Result<Insertion, Error> {
        self.tree
            .prepare(|slot| {
                let (_, mapping) = self
                    .entries
                    .published_at(slot.index())
                    .expect("original indexed Mapping");
                compare(range, mapping.range)
            })
            .map_err(|_| Error::Conflict)
    }

    pub(crate) fn overlaps(&self, range: NestRange) -> bool {
        self.position(range).is_err()
    }

    fn prepare(&self, nest: NestId) -> Result<MappingId, Error> {
        let key = self.entries.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(MappingId(Key::new(nest, key.slot(), key.generation())))
    }

    fn publish(&mut self, position: Insertion, mapping: Mapping) {
        let id = mapping.id;
        let reservation = self.entries.reserve().expect("preflighted Mapping slot");
        let key = reservation.key();
        assert_eq!(id.0.slot(), key.slot());
        assert_eq!(id.0.generation(), key.generation());
        assert!(self.entries.publish(reservation, mapping).is_ok());
        self.tree.insert(key.slot(), position);
    }

    fn key(&self, id: MappingId) -> Key<usize> {
        Key::new(self.scope, id.0.slot(), id.0.generation())
    }

    pub(crate) fn original(&mut self, id: MappingId) -> Result<&mut Mapping, Error> {
        let key = self.key(id);
        self.entries
            .get_mut(key)
            .filter(|mapping| mapping.id == id)
            .ok_or(Error::Gone)
    }

    pub(in crate::basis::nest) fn settle(&mut self, id: MappingId) {
        let original = self.original(id).expect("retained Mapping");
        assert_eq!(original.views.phase(), MemoPhase::Settled);
        assert!(
            original.projection_head.is_none(),
            "every original View unlinked"
        );
        let key = self.key(id);
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original indexed Mapping");
        let (reclamation, _) = self.entries.reclaim(key).expect("detached Mapping");
        self.entries.release(reclamation).expect("settled Mapping");
    }
}

impl Nest {
    /// Inspect the exact retained address relation, including a partially
    /// installed or withdrawing Mapping. Observation grants no access.
    pub fn observe_mapping(&self, id: MappingId) -> Result<MappingObservation, Error> {
        self.state.acquire(|state| {
            state.record(id.nest())?;
            Ok(state.address.mappings.original(id)?.relation())
        })?
    }

    /// Look up one byte in the original half-open address index. A Span
    /// reservation or a vacant slot has no Mapping target.
    pub fn mapping_at(
        &self,
        nest: NestId,
        address: NestAddress,
    ) -> Result<Option<MappingObservation>, Error> {
        self.state.acquire(|state| {
            state.record(nest)?;
            Ok(state.address.mappings.at(address))
        })?
    }
}

impl Nest {
    /// Observe the final release of the exact address relation.
    pub fn observe_retirement(
        &'static self,
        id: MappingId,
        receiver: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = super::super::NestLocator::new(self, id.nest());
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            state.record(binding.id())?;
            let mapping = state.address.mappings.original(id)?;
            if mapping
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, ())?;
            held.access(binding.state())
                .expect("original Nest")
                .address
                .mappings
                .original(id)
                .expect("validated original Mapping")
                .retirement = Some(receiver);
            Ok(())
        })?
    }

    /// Close the original Mapping and attach its one-shot retirement receiver.
    pub fn unmap_observed(
        &self,
        management: HoldingAccess<NestManagement>,
        id: MappingId,
        receipt: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut ws = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = ws.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Nest");
        receipt.plan(&mut plan);
        management.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !management
                .resolve(held)
                .map_err(Error::Pend)?
                .owns(id.nest())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            state.record(id.nest())?;
            let record = state.address.mappings.original(id)?;
            if record.retirement.is_some_and(|r| !ptr::eq(r, receipt)) {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, ())?;
            let state = held.access(&self.state).expect("Nest");
            state
                .address
                .mappings
                .original(id)
                .expect("original Mapping")
                .retirement = Some(receipt);
            state.address.mappings.close(id)?;
            Ok(())
        })?
    }

    /// Retirement is a one-way decision. The original address index and
    /// access are retained even if installation never finished.
    pub fn begin_unmap(&self, id: MappingId) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.record(id.nest())?;
            state.address.mappings.close(id)
        })?
    }
}

impl super::super::State {
    pub(in crate::basis::nest) fn close_next_source_mapping(
        &mut self,
        id: SpanId,
    ) -> Result<(), Error> {
        let pos = self
            .address
            .spans
            .next_mapping_slot(id, self.address.mappings.entries.capacity())?;
        let map = self
            .address
            .mappings
            .entries
            .published_at(pos)
            .and_then(|(_, m)| (m.placement == Placement::Reserved(id)).then_some(m.id));
        if let Some(map) = map {
            self.address.mappings.close(map)?;
        }
        Ok(())
    }
}
