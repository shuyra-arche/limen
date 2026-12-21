//! Joint native custody at the actual owner boundary.
pub mod aperture;
pub(crate) mod effect;
pub mod external;
pub mod fixed;
pub mod internal;

use {
    crate::{
        basis::mapping::{CustodyPosition, DeckId, Error, NestLocator, NestStorage, Phase, State},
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
    deck: DeckId,
    local: Slot,
    pub(crate) payload: P,
}
impl<P> Custody<P> {
    pub(crate) fn new(deck: DeckId, local: Slot, payload: P) -> Self {
        Self {
            deck,
            local,
            payload,
        }
    }
    pub(crate) fn locator(&self) -> NestLocator<'static> {
        self.deck.locator()
    }
    pub fn nest(&self) -> &'static NestStorage {
        self.deck.owner()
    }
    pub fn deck(&self) -> DeckId {
        self.deck
    }
    pub fn id(&self) -> crate::basis::mapping::NestId {
        self.deck.nest()
    }
    pub(crate) fn position(&self) -> Slot {
        self.local
    }
    fn custody_position(&self) -> CustodyPosition {
        CustodyPosition::new(self.deck, self.local)
    }

    pub(crate) fn checked_deck<'s>(
        &self,
        state: &'s State,
    ) -> Result<&'s crate::basis::mapping::deck::Deck, Error> {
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
