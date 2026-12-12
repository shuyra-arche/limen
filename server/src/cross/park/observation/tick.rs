//! Wait operations on a Tick with its own registration capacity.

use crate::{
    basis::{
        pend::{HoldingAccess, Registration},
        sign::{LocalTable, Member, RegistrationId, SignPermit, SignRights, Tick, WaitOutcome},
    },
    utils::sync::treaty::{TurnAccess, TurnPlan},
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
    fn listen(
        &self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<SignPermit>,
    ) -> Result<(), Error>;
    fn condition(&self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error>;
    fn reserve(&self, held: &mut TurnAccess<'_>, member: Member) -> Result<RegistrationId, Error>;
    fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable;
    fn locate(&self, local: RegistrationId, member: Member) -> Result<Option<Registration>, Error>;
    fn service(&self, local: RegistrationId, member: Member) -> Result<(), Error>;
}

impl<const N: usize> NativeTick for Tick<N> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        Tick::plan(self, plan);
    }

    fn check_trusted(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        Ok(self.check_trusted_held(held)?)
    }

    fn listen(
        &self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<SignPermit>,
    ) -> Result<(), Error> {
        Ok(self.authorize_held(held, holding, Some(SignRights::LISTEN))?)
    }

    fn condition(&self, held: &mut TurnAccess<'_>) -> Result<Option<WaitOutcome>, Error> {
        Ok(self.condition_held(held)?)
    }

    fn reserve(&self, held: &mut TurnAccess<'_>, member: Member) -> Result<RegistrationId, Error> {
        Ok(self.reserve_observation(held, member)?)
    }

    fn local<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut dyn LocalTable {
        self.observation_table(held)
    }

    fn locate(&self, local: RegistrationId, member: Member) -> Result<Option<Registration>, Error> {
        Ok(self.locate_observation(local, member)??)
    }

    fn service(&self, local: RegistrationId, member: Member) -> Result<(), Error> {
        Ok(self.service_grants(local, member, 1)?)
    }
}
