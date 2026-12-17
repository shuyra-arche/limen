//! Joint native custody at the actual owner boundary.
pub(crate) mod effect;
pub mod external;
pub mod fixed;
pub mod internal;
mod recovery;
pub(crate) mod view;

use {
    crate::{
        basis::nest::{DeckId, DeckLocator, Error, NestLocator, NestStorage, Phase, State},
        utils::identity::treaty::Slot,
    },
    metal::memory::mmu::table::TableId,
};

/// Observation of one native installation. It grants no access and
/// cannot settle the original CPU or requester return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallationProgress {
    Pending,
    Installed,
    Returned,
}

/// Joint custody of one native owner's original material.
#[must_use]
pub struct Custody<P> {
    binding: DeckLocator,
    local: Slot,
    pub(crate) payload: P,
}
impl<P> Custody<P> {
    pub(crate) fn new(
        locator: NestLocator<'static>,
        deck: DeckId,
        local: Slot,
        payload: P,
    ) -> Self {
        assert_eq!(locator.id(), deck.nest());
        Self {
            binding: DeckLocator::candidate(locator.slot, deck),
            local,
            payload,
        }
    }
    pub(crate) fn locator(&self) -> NestLocator<'static> {
        self.binding.locator()
    }
    pub(crate) fn binding(&self) -> DeckLocator {
        self.binding
    }
    pub fn nest(&self) -> &'static NestStorage {
        self.binding.owner()
    }
    pub fn deck(&self) -> DeckId {
        self.binding.deck()
    }
    pub fn id(&self) -> crate::basis::nest::NestId {
        self.binding.id()
    }
    pub(crate) fn position(&self) -> Slot {
        self.local
    }
    pub(crate) fn checked_deck<'s>(
        &self,
        state: &'s State,
    ) -> Result<&'s crate::basis::nest::deck::Deck, Error> {
        let deck = state.deck(self.deck())?;
        deck.check_custody(self.local)?;
        Ok(deck)
    }
    pub(crate) fn check(&self, state: &State) -> Result<(), Error> {
        self.checked_deck(state).map(|_| ())
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RootObservation {
    pub phase: Phase,
    pub root: Option<TableId>,
}
impl From<(Phase, Option<TableId>)> for RootObservation {
    fn from((phase, root): (Phase, Option<TableId>)) -> Self {
        Self { phase, root }
    }
}
impl NestStorage {
    pub fn observe_rootless(&self, id: DeckId) -> Result<RootObservation, Error> {
        self.observe_rootless_deck(id)
            .map(|phase| RootObservation { phase, root: None })
    }
}
