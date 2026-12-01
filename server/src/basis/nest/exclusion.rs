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
        self.exclusions.iter().any(Option::is_some)
    }
}
