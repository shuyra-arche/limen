//! Prepaid, independently discoverable address duties for the closed PCI profile.
use super::{Error, Nest, NestId, ProjectionId, RequesterSlotId, State};
use limen_treaty::model::InternalRange;

/// Both identities retain their original generations. The native source slot
/// cannot be reclaimed or reassigned while it holds this duty.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exclusion {
    pub projection: ProjectionId,
    pub range: InternalRange,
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
        if state.generation.is_some() || !state.exclusions.is_empty() {
            return Err(Error::State);
        }
        state.exclusions = &mut storage.0;
        Ok(())
    }

    pub fn exclusion_at(&self, nest: NestId, position: usize) -> Result<Option<Exclusion>, Error> {
        self.state.acquire(|state| {
            state.record(nest)?;
            state
                .exclusions
                .get(position)
                .copied()
                .ok_or(Error::Capacity)
        })?
    }
}

impl State {
    pub(super) fn allows_new_effect(&self, range: InternalRange) -> Result<(), Error> {
        if self
            .fixed_exclusion
            .is_some_and(|duty| duty.range.overlaps(range))
            || self
                .exclusions
                .iter()
                .flatten()
                .any(|duty| duty.range.overlaps(range))
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn has_exclusions(&self) -> bool {
        self.fixed_exclusion.is_some() || self.exclusions.iter().any(Option::is_some)
    }
}

/// One separately reserved range for the original Fixed processor. Its
/// lifetime may extend past both the original Cell use and its Mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedExclusion {
    pub projection: ProjectionId,
    pub range: InternalRange,
}

impl Nest {
    pub fn fixed_exclusion(&self, id: NestId) -> Result<Option<FixedExclusion>, Error> {
        self.state.acquire(|state| {
            state.record(id)?;
            Ok(state.fixed_exclusion)
        })?
    }

    /// After the exact original native member has left, only its local CPU
    /// may confirm that the independent address hold can be released.
    pub fn settle_fixed_exclusion(&self, duty: FixedExclusion) -> Result<(), Error> {
        self.state.acquire(|state| {
            if state.fixed_exclusion != Some(duty) {
                return Err(Error::Gone);
            }
            let context = duty.projection.context();
            if !state.fixed_processor(context)?.is_current() {
                return Err(Error::Scope);
            }
            if state.projection_retained(duty.projection)?
                || *state.context_unit_count(context)? != 0
            {
                return Err(Error::Busy);
            }
            state.fixed_exclusion = None;
            Ok(())
        })?
    }
}
