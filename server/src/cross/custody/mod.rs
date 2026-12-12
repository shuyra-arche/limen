//! Joint native custody at the actual owner boundary.
pub(crate) mod effect;
pub mod external;
pub mod fixed;
pub mod internal;
mod recovery;
pub(crate) mod view;

use {
    crate::{
        basis::nest::{DeckId, DeckLocator, Error, Nest, NestLocator, Phase, State},
        utils::identity::treaty::Slot,
    },
    metal::memory::mmu::table::TableId,
};

/// Joint custody of one native owner's original material.
#[must_use]
pub struct Custody<P> {
    locator: NestLocator,
    context: DeckId,
    local: Slot,
    pub(crate) payload: P,
}
impl<P> Custody<P> {
    pub(crate) fn new(locator: NestLocator, context: DeckId, local: Slot, payload: P) -> Self {
        assert_eq!(locator.id(), context.nest());
        Self {
            locator,
            context,
            local,
            payload,
        }
    }
    pub(crate) fn locator(&self) -> NestLocator {
        self.locator
    }
    pub(crate) fn binding(&self) -> DeckLocator {
        DeckLocator::candidate(self.locator.slot, self.context)
    }
    pub fn nest(&self) -> &'static Nest {
        self.locator.slot
    }
    pub fn context(&self) -> DeckId {
        self.context
    }
    pub fn id(&self) -> crate::basis::nest::NestId {
        self.context.nest()
    }
    pub(crate) fn position(&self) -> Slot {
        self.local
    }
    pub(crate) fn check(&self, state: &mut State) -> Result<(), Error> {
        state.check_custody(self.context, self.local)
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
impl Nest {
    pub fn observe_rootless(&self, id: DeckId) -> Result<RootObservation, Error> {
        self.observe_rootless_deck(id)
            .map(|phase| RootObservation { phase, root: None })
    }
}
