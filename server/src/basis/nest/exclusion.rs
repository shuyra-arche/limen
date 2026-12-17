//! Prepaid address exclusion retained independently of the original view.
use super::{Error, NestStorage, Phase, PierId, State, ViewId};
use limen_treaty::model::NestRange;

/// The view identifies its exact generation and the source its original
/// permanent control position. The source remains reserved until this duty ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exclusion {
    pub view: ViewId,
    pub range: NestRange,
    pub source: PierId,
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

impl NestStorage {
    /// Paid before publication. Conflict checks visit at most this many positions.
    pub fn track_exclusions<const N: usize>(
        &mut self,
        storage: &'static mut ExclusionStorage<N>,
    ) -> Result<(), Error> {
        let state = self.state.get_mut();
        if N == 0 {
            return Err(Error::Capacity);
        }
        if state.entry.generation.is_some() || !state.address.exclusions.is_empty() {
            return Err(Error::State);
        }
        state.address.exclusions = &mut storage.0;
        Ok(())
    }
}

impl State {
    pub(crate) fn publish_exclusion(&mut self, position: usize, duty: Exclusion) {
        assert!(self.address.exclusions[position].replace(duty).is_none());
    }

    /// Admit a disjoint address exclusion. The caller has already checked
    /// its original native owner and operation authority in this Turn.
    pub(crate) fn prepay_disjoint_exclusion(
        &mut self,
        view: ViewId,
        source: PierId,
    ) -> Result<Exclusion, Error> {
        let deck = view.deck();
        if self.nest(deck.nest())?.phase != Phase::Living
            || self.deck(deck)?.phase() != Phase::Living
        {
            return Err(Error::Shut);
        }
        let position = self.address.vacant_exclusion()?;
        if !self.view_retained(view)? {
            return Err(Error::Gone);
        }
        let range = self.address.memo_range(view.memo())?;
        self.address.allows_new_effect(range)?;
        let duty = Exclusion {
            view,
            range,
            source,
        };
        self.publish_exclusion(position, duty);
        Ok(duty)
    }

    /// The original native owner has proved its own exit. Only the exact
    /// retained range obligation may now leave the shared directory.
    pub(crate) fn settle_exclusion(&mut self, duty: Exclusion) -> Result<(), Error> {
        self.nest(duty.view.memo().nest())?;
        let position = self
            .address
            .exclusions
            .iter()
            .position(|entry| *entry == Some(duty))
            .ok_or(Error::Gone)?;
        if self.view_retained(duty.view)? {
            return Err(Error::Busy);
        }
        self.address.exclusions[position] = None;
        Ok(())
    }
}

impl crate::basis::nest::NestLocator<'_> {
    pub fn exclusion_at(self, position: usize) -> Result<Option<Exclusion>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            state.nest(nest)?;
            state
                .address
                .exclusions
                .get(position)
                .copied()
                .ok_or(Error::Capacity)
        })?
    }
}
