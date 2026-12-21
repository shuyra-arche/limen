//! The two directions of a source binding share one admission and withdrawal.
//! A binding can be found from either owner after authority is revoked.

use super::super::{NestId, NestStorage, SpanId};
use crate::{
    basis::{
        hold::{self, Flat, RecoveryWindow},
        pend::{PreparedUse, RegisteredUse, Registration},
    },
    utils::{identity::treaty::Key, sync::treaty::TurnAccess},
};

/// The prepaid return address is stored beside the original content issue.
/// Only the Pager can interpret the key or bind it to the two grant records.
#[derive(PartialEq, Eq)]
pub(in crate::basis) struct Binding(Key<NestId>);

impl Binding {
    fn new(span: SpanId) -> Self {
        Self(span.local().in_scope(span.nest()))
    }

    fn original(&self) -> SpanId {
        SpanId::at(self.0.scope(), self.0.local())
    }
}

impl Flat {
    /// One reverse lookup position per original content issue, including
    /// while its source is draining.
    pub fn recovery_span(&self) -> Result<Option<SpanId>, hold::Error> {
        self.inspect_binding(|binding| binding.map(Binding::original))
    }
}

impl RecoveryWindow {
    pub(super) fn check_vacant(&self, held: &mut TurnAccess<'_>) -> Result<(), hold::Error> {
        self.validate(held)?;
        if self.binding(held)?.is_some() {
            return Err(hold::Error::Capacity);
        }
        Ok(())
    }

    pub(super) fn register(
        &self,
        held: &mut TurnAccess<'_>,
        span: SpanId,
        span_use: &PreparedUse,
    ) -> Result<[RegisteredUse; 2], hold::Error> {
        let [source, select] = self.prepare_roles(held, span.use_target())?;
        PreparedUse::check_group(held, [span_use, &source, &select].into_iter())?;
        self.attach(held, Binding::new(span));
        Ok([source.publish(held), select.publish(held)])
    }

    pub(super) fn check_bound(
        &self,
        held: &mut TurnAccess<'_>,
        nest: &NestStorage,
        span: SpanId,
    ) -> Result<(), hold::Error> {
        if !span.names_storage(nest) || self.binding(held)?.map(Binding::original) != Some(span) {
            return Err(hold::Error::Gone);
        }
        Ok(())
    }

    pub(super) fn unregister(
        &self,
        held: &mut TurnAccess<'_>,
        nest: &NestStorage,
        span: SpanId,
        registrations: [Registration; 2],
    ) -> Result<(), hold::Error> {
        self.check_bound(held, nest, span)?;
        for original in registrations {
            if original.retirement_target(held)?.is_none() {
                return Err(hold::Error::Gone);
            }
        }
        self.detach(held, Binding::new(span));
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/mapping/pager/binding.rs"]
mod tests;
