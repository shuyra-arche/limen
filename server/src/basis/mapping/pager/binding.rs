//! The two directions of a source binding share one admission and withdrawal.
//! A binding can be found from either owner after authority is revoked.

use super::super::{Error, NestId, NestStorage, SpanId, State};
use crate::{
    basis::{
        hold::{self, Flat, RecoveryWindow},
        pend::{PreparedUse, RegisteredUse, Registration},
    },
    utils::{
        identity::treaty::{Key, Outcome, Slot},
        sync::treaty::TurnAccess,
    },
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
            if !original.registered(held)? {
                return Err(hold::Error::Gone);
            }
        }
        for original in registrations {
            original
                .unregister(held)
                .expect("original source registration");
        }
        self.detach(held, Binding::new(span));
        Ok(())
    }
}

/// A reservation can outlive withdrawal. Retain that outcome to keep the
/// ordinary path closed until the *reservation* is removed and reissued.
pub(in crate::basis::mapping) struct Source(Outcome<Slot, ()>);

impl Source {
    pub(in crate::basis::mapping) fn ordinary() -> Self {
        Self(Outcome::Vacant)
    }

    pub(in crate::basis::mapping) fn bound(&self) -> bool {
        self.0.pending().is_some()
    }

    // The Span can initialize an ordinary position. Only Pager can
    // supply a live source or its final withdrawal.
    pub(in crate::basis::mapping) fn advance(&mut self, next: Self) {
        assert!(matches!(
            (&self.0, &next.0),
            (Outcome::Vacant, Outcome::Pending(_)) | (Outcome::Pending(_), Outcome::Ready(()))
        ));
        *self = next;
    }
}

impl State {
    pub(super) fn bound_source(&self, id: SpanId) -> Result<Slot, Error> {
        self.span_source(id)?
            .0
            .pending()
            .copied()
            .ok_or(Error::Shut)
    }

    pub(in crate::basis::mapping) fn recoverable_span(&self, id: SpanId) -> Result<bool, Error> {
        Ok(self.span_source(id)?.0.use_result().is_some())
    }

    pub(super) fn bind_source(&mut self, id: SpanId, position: Slot) {
        self.advance_span_source(id, Source(Outcome::Pending(position)));
    }

    pub(super) fn withdraw_source(&mut self, id: SpanId, position: Slot) {
        assert_eq!(self.bound_source(id), Ok(position));
        self.advance_span_source(id, Source(Outcome::Ready(())));
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/mapping/pager/binding.rs"]
mod tests;
