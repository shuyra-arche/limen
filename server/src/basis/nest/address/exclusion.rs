//! Prepaid address exclusion retained independently of the original projection.
use super::super::{ContextId, Error, Nest, NestId, Phase, ProjectionId, RequesterSlotId, State};
use limen_treaty::model::NestRange;

/// The projection identifies its exact generation and the source its original
/// permanent control position. The source remains reserved until this duty ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exclusion {
    pub projection: ProjectionId,
    pub range: NestRange,
    pub source: RequesterSlotId,
}

pub struct ExclusionStorage<const N: usize>([Option<Exclusion>; N]);

impl<const N: usize> ExclusionStorage<N> {
    pub const fn new() -> Self {
        Self([None; N])
    }
}

impl<const N: usize> Default for ExclusionStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl Nest {
    /// Paid before publication. Conflict checks visit at most this many positions.
    pub fn track_exclusions<const N: usize>(
        &mut self,
        storage: &'static mut ExclusionStorage<N>,
    ) -> Result<(), Error> {
        let state = self.state.get_mut();
        if N == 0 {
            return Err(Error::Capacity);
        }
        if state.generation.is_some() || !state.address.exclusions.is_empty() {
            return Err(Error::State);
        }
        state.address.exclusions = &mut storage.0;
        Ok(())
    }

    pub fn exclusion_at(&self, nest: NestId, position: usize) -> Result<Option<Exclusion>, Error> {
        self.state.acquire(|state| {
            state.record(nest)?;
            state
                .address
                .exclusions
                .get(position)
                .copied()
                .ok_or(Error::Capacity)
        })?
    }
}

impl State {
    pub(crate) fn allows_new_effect(&self, range: NestRange) -> Result<(), Error> {
        if self
            .address
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.range.overlaps(range))
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn has_exclusions(&self) -> bool {
        self.address.exclusions.iter().any(Option::is_some)
    }

    pub(crate) fn has_context_exclusions(&self, context: ContextId) -> bool {
        self.address
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.projection.context() == context)
    }

    pub(crate) fn vacant_exclusion(&self) -> Result<usize, Error> {
        self.address
            .exclusions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn publish_exclusion(&mut self, position: usize, duty: Exclusion) {
        assert!(self.address.exclusions[position].replace(duty).is_none());
    }

    /// Admit a disjoint address exclusion. The caller has already checked
    /// its original native owner and operation authority in this Turn.
    pub(crate) fn prepay_disjoint_exclusion(
        &mut self,
        projection: ProjectionId,
        source: RequesterSlotId,
    ) -> Result<Exclusion, Error> {
        let context = projection.context();
        if self.record(context.nest())?.phase != Phase::Open
            || self.context_phase(context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        let position = self.vacant_exclusion()?;
        if !self.projection_retained(projection)? {
            return Err(Error::Gone);
        }
        let range = self.mapping_range(projection.mapping())?;
        self.allows_new_effect(range)?;
        let duty = Exclusion {
            projection,
            range,
            source,
        };
        self.publish_exclusion(position, duty);
        Ok(duty)
    }

    pub(crate) fn check_exclusion(&self, duty: Exclusion) -> Result<(), Error> {
        self.address
            .exclusions
            .contains(&Some(duty))
            .then_some(())
            .ok_or(Error::Gone)
    }

    /// The original native owner has proved its own exit. Only the exact
    /// retained range obligation may now leave the shared directory.
    pub(crate) fn settle_exclusion(&mut self, duty: Exclusion) -> Result<(), Error> {
        self.record(duty.projection.mapping().nest())?;
        let position = self
            .address
            .exclusions
            .iter()
            .position(|entry| *entry == Some(duty))
            .ok_or(Error::Gone)?;
        if self.projection_retained(duty.projection)? {
            return Err(Error::Busy);
        }
        self.address.exclusions[position] = None;
        Ok(())
    }
}
