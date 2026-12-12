//! Pair verification and audience-limited access to retained decisions.
use super::{
    Error,
    route::{Grant, Route, RouteId, RouteRef},
};
use crate::{
    basis::unit::ExecutionBindingId,
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

impl RouteRef {
    pub(crate) fn original<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        current: ExecutionBindingId,
    ) -> Result<&'a mut Route, Error> {
        self.original_held(held, current)?.ok_or(Error::Denied)
    }

    pub(crate) fn identify(
        self,
        held: &mut TurnAccess<'_>,
        receipt: Grant,
        current: ExecutionBindingId,
        required: u8,
        inspect: bool,
    ) -> Result<RouteId, Error> {
        if !receipt.belongs_to(self) {
            return Err(Error::Denied);
        }
        receipt.observation(current, required)?;
        let route = self.original(held, current)?;
        if inspect && !route.open {
            return Err(Error::Denied);
        }
        if inspect && !route.supports_inspect() {
            return Err(Error::Unsupported);
        }
        Ok(route.id)
    }
}

impl Grant {
    pub(crate) fn request_route(self) -> Result<RouteRef, Error> {
        self.route().ok_or(Error::Denied)
    }

    pub(crate) fn receipt<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        current: ExecutionBindingId,
        required: u8,
    ) -> Result<(&'a mut Route, bool), Error> {
        self.observe_held(held, current, required)?
            .ok_or(Error::Denied)
    }

    pub(crate) fn observation(
        self,
        current: ExecutionBindingId,
        required: u8,
    ) -> Result<bool, Error> {
        self.permits(current, required).ok_or(Error::Denied)
    }

    pub(crate) fn plan_receipt(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan_observation(plan).ok_or(Error::Denied)
    }
}
