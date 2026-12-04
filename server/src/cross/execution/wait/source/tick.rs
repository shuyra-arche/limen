//! Wait operations on a Tick with its own registration capacity.

use crate::{
    basis::{
        pend::Registration,
        sign::{LocalTable, Member, RegistrationId, SignPermit, SignRights, Tick, WaitOutcome},
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use super::Error;

/// A resident Tick supplied as a wait source, at any native capacity.
#[expect(
    private_bounds,
    reason = "only the native Tick may expose its wait operations"
)]
pub trait TickSource: NativeTick {}

impl<const N: usize> TickSource for Tick<N> {}

pub(super) trait NativeTick: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn check_trusted(&self, held: &mut TurnAccess<'_>) -> Result<(), Error>;
    fn listen(&self, held: &mut TurnAccess<'_>, permit: SignPermit) -> Result<(), Error>;
    fn condition(&self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error>;
    fn reserve(&self, held: &mut TurnAccess<'_>, member: Member) -> Result<RegistrationId, Error>;
    fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable;
    fn locate(&self, local: RegistrationId, member: Member) -> Result<Option<Registration>, Error>;
    fn service(&self) -> Result<(), Error>;
}

impl<const N: usize> NativeTick for Tick<N> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.state).expect("Tick source");
    }

    fn check_trusted(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        Ok(held.access(&self.state).expect("Tick").check_trusted()?)
    }

    fn listen(&self, held: &mut TurnAccess<'_>, permit: SignPermit) -> Result<(), Error> {
        Ok(held
            .access(&self.state)
            .expect("Tick")
            .authorize(permit, SignRights::LISTEN)?)
    }

    fn condition(&self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error> {
        Ok(held.access(&self.state).expect("Tick").immediate()?)
    }

    fn reserve(&self, held: &mut TurnAccess<'_>, member: Member) -> Result<RegistrationId, Error> {
        let state = held.access(&self.state).expect("Tick");
        let owner = state.identity().source_id();
        Ok(state.links.reserve(owner, member)?)
    }

    fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable {
        &mut held.access(&self.state).expect("Tick").links
    }

    fn locate(&self, local: RegistrationId, member: Member) -> Result<Option<Registration>, Error> {
        Ok(self
            .state
            .acquire(|state| state.links.linked_grant(local, member))??)
    }

    fn service(&self) -> Result<(), Error> {
        Ok(self.service_grants(1)?)
    }
}
