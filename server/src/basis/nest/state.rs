//! The original logical Nest, Context references and retained obligations.

use super::*;

/// Stable storage for the original Nest. Its identity remains discoverable
/// during Draining until the original whole-tree returns are acknowledged.
pub struct Nest {
    pub(crate) state: TurnLock<State>,
}

pub(crate) struct State {
    pub(super) address: Address,
    pub(crate) recovery: &'static mut [Option<recovery::Recovery>],
    pub(crate) requests: &'static mut [recovery::request::Entry],
    pub(crate) generation: Option<Generation>,
    pub(crate) record: Option<Record>,
    pub(super) contexts: Contexts,
    pub(super) projection_index: ProjectionIndex,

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
        if self.address.mappings.overlaps(range) {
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

impl Nest {
    pub fn new<const S: usize, const M: usize, const P: usize, const C: usize, const A: usize>(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MappingStorage<M>,
        projections: &'static mut ProjectionStorage<P>,
        contexts: &'static mut ContextStorage<C>,
        associations: &'static mut AssociationStorage<A>,
    ) -> Result<Self, Error> {
        let address = Address::new(spans, mappings)?;
        let projection_index = ProjectionIndex::new(projections)?;
        let contexts = Contexts::new(contexts, associations)?;
        Ok(Self {
            state: TurnLock::new(State {
                address,
                recovery: &mut [],
                requests: &mut [],
                generation: None,
                record: None,
                contexts,
                projection_index,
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
