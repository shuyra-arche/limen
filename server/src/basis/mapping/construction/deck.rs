//! The initial Deck grant and its original fallback close duty.
use super::{
    BranchRevoker, Close, Error, HoldingAccess, NestStorage, RootSupply, TurnAccess, TurnMode,
    TurnPlan,
};
use crate::basis::mapping::{DeckId, DeckPermit};

/// Only the first Deck issuer may publish the root or found its Nest.
pub(in crate::basis) struct IssueSeal(());
pub(in crate::basis) struct FoundingSeal(());

/// The original shutdown duty for one Deck generation. It remains usable
/// after the first holding is released or revoked.
pub type DeckClose = Close<DeckId>;

impl DeckClose {
    pub const fn new() -> Self {
        Self::empty(())
    }

    pub fn shut(&self, nest: &NestStorage, id: DeckId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest.locate(id.nest()), id, mode, |_, state| {
            state.close_deck(id)
        })
    }

    pub fn acknowledge(&self, nest: &NestStorage, id: DeckId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(
            nest.locate(id.nest()),
            id,
            mode,
            |original, state| match state.deck(id) {
                Ok(_) => Err(Error::Busy),
                Err(Error::Gone) => {
                    *original = None;
                    Ok(())
                }
                Err(error) => Err(error),
            },
        )
    }
}

impl Default for DeckClose {
    fn default() -> Self {
        Self::new()
    }
}

/// Shared record supply, independent first holding and original shutdown duty.
pub struct DeckPublication {
    supply: RootSupply<DeckPermit>,
    close: &'static DeckClose,
}

impl DeckPublication {
    pub const fn new(supply: RootSupply<DeckPermit>, close: &'static DeckClose) -> Self {
        Self { supply, close }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.supply.plan(plan);
        self.close.plan(plan);
    }

    pub(crate) fn publish(
        self,
        nest: &NestStorage,
        held: &mut TurnAccess<'_>,
        permit: DeckPermit,
    ) -> Result<(HoldingAccess<DeckPermit>, BranchRevoker), Error> {
        self.close.check_empty(held)?;
        let origin = nest.origin_held(held, permit.id.nest())?;
        let close = self.close;
        self.supply
            .issue(held, origin, permit, IssueSeal(()), |held, _| {
                close.install(held, permit.id);
            })
            .map_err(Error::Pend)
    }

    pub(crate) fn publish_first(
        self,
        nest: &'static NestStorage,
        destination: super::super::NestDestination<'_>,
        held: &mut TurnAccess<'_>,
        permit: DeckPermit,
    ) -> Result<
        (
            crate::basis::cage::Published<super::super::NestOwner>,
            HoldingAccess<DeckPermit>,
            BranchRevoker,
        ),
        Error,
    > {
        self.close.check_empty(held)?;
        let published = destination.publish_first(
            held,
            nest.locate(permit.id.nest()),
            None,
            self.supply,
            permit,
            FoundingSeal(()),
        )?;
        // Preflighted above. Keep this appointment and the original
        // publication in one Turn, with no further fallible operation.
        self.close.install(held, permit.id);
        Ok(published)
    }
}
