//! The original logical Nest, Context references and retained obligations.

use super::*;

/// Stable storage for the original Nest. Its identity remains discoverable
/// during Draining until the original whole-tree returns are acknowledged.
pub struct Nest {
    pub(crate) state: TurnLock<State>,
}

pub(crate) struct State {
    pub(crate) exclusions: &'static mut [Option<Exclusion>],
    pub(crate) recovery: &'static mut [Option<recovery::Recovery>],
    pub(crate) requests: &'static mut [recovery::request::Entry],
    pub(crate) generation: Option<Generation>,
    pub(crate) record: Option<Record>,
    pub(crate) contexts: ContextIndex,
    pub(super) associations: context::association::Associations,
    pub(crate) members: Option<context::members::Members>,
    pub(super) projection_index: ProjectionIndex,

    pub(crate) spans: SpanIndex,
    pub(super) mappings: MappingIndex,
}

pub(crate) struct Record {
    pub(crate) id: NestId,
    pub(crate) domain: Option<NestRange>,
    pub(crate) phase: Phase,
    pub(crate) recoverable_refs: usize,
}

impl State {
    pub(crate) fn check_reservation(&self, range: NestRange) -> Result<(), Error> {
        if self
            .record
            .as_ref()
            .and_then(|r| r.domain)
            .is_some_and(|domain| !domain.covers(range))
        {
            return Err(Error::Scope);
        }
        // Reservations own logical coordinates, not native effects. A retained
        // exclusion is checked when a new effect is admitted.
        if self.mappings.overlaps(range) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn record(&mut self, id: NestId) -> Result<&mut Record, Error> {
        self.record
            .as_mut()
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn prepare_execution(
        &mut self,
        binding: ContextRef,
        unit: crate::basis::unit::UnitId,
    ) -> Result<PreparedExecution, Error> {
        let record = self.record(binding.id())?;
        if record.phase != Phase::Open {
            return Err(Error::Shut);
        }
        let count = record
            .recoverable_refs
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        if self.context_phase(binding.context())? != Phase::Open {
            return Err(Error::Shut);
        }
        let position = self
            .members
            .as_mut()
            .map(context::members::Members::reserve)
            .transpose()?;
        self.record(binding.id())
            .expect("checked Nest")
            .recoverable_refs = count;
        self.context_record(binding.context())
            .expect("original Context")
            .preparing_units += 1;
        Ok(PreparedExecution {
            binding,
            unit,
            position,
        })
    }

    /// The caller jointly rechecked native admission, projections and the
    /// original Unit reservation. Make its exact member visible with the Unit.
    pub(crate) fn publish_execution(&mut self, prepared: PreparedExecution) -> ExecutionRef {
        let PreparedExecution {
            binding,
            unit,
            position,
        } = prepared;
        let context = self
            .context_record(binding.context())
            .expect("prepared Context");
        assert_eq!(context.view.phase, Phase::Open);
        context.preparing_units -= 1;
        context.units += 1;
        let position = position.map(|reservation| {
            self.members
                .as_mut()
                .expect("prepared member directory")
                .publish(reservation, binding.context(), unit)
        });
        ExecutionRef { binding, position }
    }

    pub(crate) fn cancel_execution(&mut self, prepared: PreparedExecution) {
        let PreparedExecution {
            binding, position, ..
        } = prepared;
        if let Some(position) = position {
            self.members
                .as_mut()
                .expect("prepared member directory")
                .cancel(position);
        }
        self.context_record(binding.context())
            .expect("prepared Context")
            .preparing_units -= 1;
        self.record(binding.id())
            .expect("prepared Nest")
            .recoverable_refs -= 1;
    }

    pub(crate) fn release(
        &mut self,
        id: ContextId,
        unit: crate::basis::unit::UnitId,
        position: Option<Key<usize>>,
    ) -> Result<(), Error> {
        let count = self
            .record(id.nest())?
            .recoverable_refs
            .checked_sub(1)
            .ok_or(Error::State)?;
        if *self.context_unit_count(id)? == 0 {
            return Err(Error::State);
        }
        match (&mut self.members, position) {
            (Some(members), Some(position)) => members.remove(position, id, unit)?,
            (None, None) => {}
            _ => return Err(Error::State),
        }
        *self.context_unit_count(id).expect("original Context") -= 1;
        self.record(id.nest())
            .expect("checked Nest")
            .recoverable_refs = count;
        Ok(())
    }
}

/// A non-cloneable execution-lifetime relation. Only Unit publication can
/// commit it; the original Ended commit explicitly consumes its count.
pub(crate) struct ExecutionRef {
    binding: ContextRef,
    position: Option<Key<usize>>,
}

/// Owns a private member slot (if supplied) and one Nest/Context retention.
/// The reservation stays outside the live member index until publication.
#[must_use]
pub(crate) struct PreparedExecution {
    binding: ContextRef,
    unit: crate::basis::unit::UnitId,
    position: Option<crate::metal::identity::treaty::Reservation<usize>>,
}

impl ExecutionRef {
    pub(crate) fn context(&self) -> ContextId {
        self.binding.context()
    }

    pub(crate) fn binding(&self) -> ContextRef {
        self.binding
    }
    pub(crate) fn position(&self) -> Option<Key<usize>> {
        self.position
    }
}

/// Locates the Nest itself, independently of its Contexts and native owners.
#[derive(Clone, Copy)]
pub(crate) struct NestLocator {
    pub(crate) slot: &'static Nest,
    pub(crate) id: NestId,
}

impl NestLocator {
    pub(crate) fn new(slot: &'static Nest, id: NestId) -> Self {
        Self { slot, id }
    }

    pub(crate) fn id(self) -> NestId {
        self.id
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        &self.slot.state
    }
}

/// Copyable locator for one generational Context in its original Nest.
/// Actual execution requires a live association and an admitted Unit.
#[derive(Clone, Copy)]
pub(crate) struct ContextRef {
    pub(super) nest: NestLocator,
    position: Key<()>,
}

impl ContextRef {
    /// Only a candidate until the original Bind grant, Unit and Nest are
    /// checked jointly. A caller-supplied identity alone does not admit a Unit.
    pub(crate) fn candidate(nest: &'static Nest, context: ContextId) -> Self {
        Self {
            nest: NestLocator::new(nest, context.nest()),
            position: context.directory_position(),
        }
    }

    pub(crate) fn id(self) -> NestId {
        self.nest.id()
    }

    pub(crate) fn context(self) -> ContextId {
        ContextId::at(self.nest.id(), self.position)
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        self.nest.state()
    }

    pub(crate) fn owner(self) -> &'static Nest {
        self.nest.slot
    }

    pub(crate) fn locator(self) -> NestLocator {
        self.nest
    }
    pub(crate) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.record(self.id())?.phase != Phase::Open
            || state.context_phase(self.context())? != Phase::Open
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
    /// Existing v2 execution may continue within its original open Context.
    /// General domains gain no new entry after their parent closes.
    pub(crate) fn check_continuation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.context_phase(self.context())? != Phase::Open {
            return Err(Error::Shut);
        }
        let parent = state.record(self.id())?;
        if parent.phase == Phase::Open
            || (parent.phase == Phase::Shutting && parent.domain.is_none())
        {
            Ok(())
        } else {
            Err(Error::Shut)
        }
    }

    pub(crate) fn check_retained(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.record(self.id())?.phase == Phase::Draining
            || state.context_phase(self.context())? == Phase::Draining
        {
            return Err(Error::Shut);
        }
        Ok(())
    }
}

impl Nest {
    pub fn new<const S: usize, const M: usize, const P: usize, const C: usize, const A: usize>(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MappingStorage<M>,
        projections: &'static mut ProjectionStorage<P>,
        contexts: &'static mut ContextStorage<C>,
        associations: &'static mut AssociationStorage<A>,
    ) -> Result<Self, Error> {
        let mappings = MappingIndex::new(mappings)?;
        let projection_index = ProjectionIndex::new(projections)?;
        let contexts = ContextIndex::new(contexts)?;
        let associations = context::association::Associations::new(associations)?;
        Ok(Self {
            state: TurnLock::new(State {
                exclusions: &mut [],
                recovery: &mut [],
                requests: &mut [],
                generation: None,
                record: None,
                contexts,
                associations,
                members: None,
                projection_index,
                spans: SpanIndex::new(spans)?,
                mappings,
            }),
        })
    }

    pub fn observe(&self, id: NestId) -> Result<Observation, Error> {
        self.state.acquire(|state| {
            let record = state.record(id)?;
            Ok(Observation {
                domain: record.domain,
                phase: record.phase,
                recoverable_refs: record.recoverable_refs,
            })
        })?
    }
}
