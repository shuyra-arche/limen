//! Prepaid address exclusion retained independently of the original view.
use super::{DeckId, Error, NestStorage, Phase, PierId, State, ViewId};
use limen_treaty::model::NestRange;

/// The view identifies its exact generation and the source its original
/// permanent control position. The source remains reserved until this duty ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exclusion {
    pub view: ViewId,
    pub range: NestRange,
    pub source: PierId,
}

impl NestStorage {
    /// Supply empty positions before publication. Only the original owner
    /// may create a duty. Each conflict check visits at most this slice.
    pub fn track_exclusions(
        &mut self,
        storage: &'static mut [Option<Exclusion>],
    ) -> Result<(), Error> {
        let state = self.state.get_mut();
        if storage.is_empty() {
            return Err(Error::Capacity);
        }
        if state.entry.generation.is_some()
            || !state.exclusions.is_empty()
            || storage.iter().any(Option::is_some)
        {
            return Err(Error::State);
        }
        state.exclusions = storage;
        Ok(())
    }
}

impl State {
    pub(crate) fn has_view_exclusion(&self, source: PierId, view: ViewId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source && duty.view == view)
    }

    pub(crate) fn has_source_exclusions(&self, source: PierId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source)
    }

    pub(crate) fn allows_new_effect(&self, range: NestRange) -> Result<(), Error> {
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

    pub(crate) fn has_exclusions(&self) -> bool {
        self.exclusions.iter().any(Option::is_some)
    }

    pub(crate) fn has_deck_exclusions(&self, deck: DeckId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.view.deck() == deck)
    }

    pub(crate) fn vacant_exclusion(&self) -> Result<usize, Error> {
        self.exclusions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn check_exclusion(&self, duty: Exclusion) -> Result<(), Error> {
        self.exclusions
            .contains(&Some(duty))
            .then_some(())
            .ok_or(Error::Gone)
    }

    pub(crate) fn publish_exclusion(&mut self, position: usize, duty: Exclusion) {
        assert!(self.exclusions[position].replace(duty).is_none());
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
        let position = self.vacant_exclusion()?;
        if !self.view_retained(view)? {
            return Err(Error::Gone);
        }
        let range = self.memo_range(view.memo())?;
        self.allows_new_effect(range)?;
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
            .exclusions
            .iter()
            .position(|entry| *entry == Some(duty))
            .ok_or(Error::Gone)?;
        if self.view_retained(duty.view)? {
            return Err(Error::Busy);
        }
        self.exclusions[position] = None;
        Ok(())
    }
}

impl crate::basis::mapping::NestLocator<'_> {
    pub fn exclusion_at(self, position: usize) -> Result<Option<Exclusion>, Error> {
        let nest = self.id();
        self.slot.state.acquire(|state| {
            state.nest(nest)?;
            state
                .exclusions
                .get(position)
                .copied()
                .ok_or(Error::Capacity)
        })?
    }
}
