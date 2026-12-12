//! Pair verification and audience-limited access to retained decisions.
use super::{
    Error, History, ReceiptRights,
    delivery::result_for,
    record::Observed,
    route::{Grant, Route, RouteId, RouteRef},
};
use crate::{
    basis::unit::{CallResult, ExecutionBindingId},
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

use limen_treaty::{
    reply::{Phase, Tag, Transport},
    routing::{Form, ReceiptAccess, ReceiptOperation},
};

pub(crate) enum ReceiptReply {
    Immediate(CallResult),
    Wait,
}

impl Route {
    /// Re-evaluate on the committing Turn. A decision that arrived during
    /// output preparation takes precedence over parking the observer.
    pub(crate) fn access_receipt(
        &mut self,
        access: &ReceiptAccess,
        body: bool,
    ) -> Result<ReceiptReply, History> {
        if access.operation == ReceiptOperation::Forget {
            return Ok(ReceiptReply::Immediate(CallResult::Register(
                self.forget(access.sequence)?,
            )));
        }
        let phase = match self.observe(access.sequence)? {
            Observed::Unpublished => Phase::Unpublished,
            Observed::Resolved(decision) => {
                return Ok(ReceiptReply::Immediate(result_for(
                    decision,
                    access.form == Form::Buffer,
                    body,
                )));
            }
            Observed::Received => Phase::Received,
            Observed::Admitted => Phase::Admitted,
        };
        if access.operation == ReceiptOperation::Wait && phase != Phase::Unpublished {
            return Ok(ReceiptReply::Wait);
        }
        Ok(ReceiptReply::Immediate(CallResult::Register([
            Tag::new(Transport::Ok, phase).encode(),
            0,
            0,
        ])))
    }
}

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
        required: ReceiptRights,
        inspect: bool,
    ) -> Result<RouteId, Error> {
        if !receipt.belongs_to(self) || (inspect && required != ReceiptRights::FULL) {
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
        operation: ReceiptOperation,
    ) -> Result<(&'a mut Route, bool), Error> {
        let required = match operation {
            ReceiptOperation::Poll | ReceiptOperation::Wait => ReceiptRights::STATUS,
            ReceiptOperation::Forget => ReceiptRights::FORGET,
        };
        self.observe_held(held, current, required)?
            .ok_or(Error::Denied)
    }

    pub(crate) fn observation(
        self,
        current: ExecutionBindingId,
        required: ReceiptRights,
    ) -> Result<bool, Error> {
        self.permits(current, required).ok_or(Error::Denied)
    }

    pub(crate) fn plan_receipt(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan_observation(plan).ok_or(Error::Denied)
    }
}
