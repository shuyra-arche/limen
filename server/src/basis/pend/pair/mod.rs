//! One founding operation for the original request authority, its receipt
//! and an optional independent observer. Only resident storage varies with
//! State. The two authority roles and their constructors stay closed here.

use crate::{
    basis::{
        cage::{self, ObjectSlot, Published},
        unit::ExecutionBindingId,
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};

mod publication;
pub(in crate::basis) use publication::FoundingSeal;
pub(crate) use publication::Prepared;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiptRights(u8);

impl ReceiptRights {
    pub const STATUS: Self = Self(1);
    const BODY: Self = Self(2);
    pub(crate) const FORGET: Self = Self(4);
    pub const FULL: Self = Self(Self::STATUS.0 | Self::BODY.0 | Self::FORGET.0);

    pub(crate) fn for_identify(mask: u8) -> Option<Self> {
        (mask & Self::STATUS.0 != 0 && mask & !Self::FULL.0 == 0).then_some(Self(mask))
    }

    fn includes(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
}

pub(crate) struct Relation<State> {
    original: ExecutionBindingId,
    state: State,
}

pub struct Slot<State>(ObjectSlot<Relation<State>>);

impl<State> Slot<State> {
    pub const fn new() -> Self {
        Self(ObjectSlot::new())
    }
}

impl<State> Default for Slot<State> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Grant<State: 'static> {
    reference: Reference<State>,
    role: Role,
}

#[derive(Clone, Copy)]
enum Role {
    Route,
    Receipt {
        rights: ReceiptRights,
        audience: ExecutionBindingId,
    },
}

pub(crate) type Reference<State> = cage::ObjectKey<Relation<State>>;

impl<S> Copy for Grant<S> {}
impl<S> Clone for Grant<S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S: Send> Grant<S> {
    pub(crate) fn route(self) -> Option<Reference<S>> {
        matches!(self.role, Role::Route).then_some(self.reference)
    }

    pub(crate) fn belongs_to(self, candidate: Reference<S>) -> bool {
        self.reference == candidate
    }

    pub(crate) fn permits(
        self,
        current: ExecutionBindingId,
        required: ReceiptRights,
    ) -> Option<bool> {
        let Role::Receipt { rights, audience } = self.role else {
            return None;
        };
        (audience == current && rights.includes(required))
            .then_some(rights.includes(ReceiptRights::BODY))
    }

    pub(crate) fn plan_observation(self, plan: &mut TurnPlan<'_, '_>) -> Option<()> {
        if !matches!(self.role, Role::Receipt { .. }) {
            return None;
        }
        self.reference.plan(plan);
        Some(())
    }

    pub(crate) fn observe_held<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        current: ExecutionBindingId,
        required: ReceiptRights,
    ) -> Result<Option<(&'a mut S, bool)>, cage::Error> {
        let Some(body) = self.permits(current, required) else {
            return Ok(None);
        };
        let resident = self.reference.resident_mut(held)?;
        Ok(Some((&mut resident.state, body)))
    }
}

impl<S: Send> Reference<S> {
    pub(crate) fn original_held<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        current: ExecutionBindingId,
    ) -> Result<Option<&'a mut S>, cage::Error> {
        let resident = self.resident_mut(held)?;
        Ok((resident.original == current).then_some(&mut resident.state))
    }
}

/// Only the publisher may finish existing work in detached custody.
pub(crate) type Owner<S> = Published<Relation<S>>;

impl<S: Send> Owner<S> {
    pub(crate) fn matches(&self, candidate: Reference<S>) -> bool {
        candidate == self.object_key()
    }

    pub(crate) fn holds(&self, grant: Grant<S>) -> bool {
        grant.belongs_to(self.object_key())
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.plan_custody(plan);
    }

    pub(crate) fn update(
        &self,
        held: &mut TurnAccess<'_>,
        update: impl FnOnce(&mut S),
    ) -> Result<(), cage::Error> {
        self.update_resident(held, |relation| update(&mut relation.state))
    }

    pub(crate) fn retained<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut S, cage::Error> {
        let relation = self.retained_mut(held)?;
        Ok(&mut relation.state)
    }

    pub(crate) fn retire_if(
        &self,
        mode: TurnMode,
        ready: impl FnOnce(&S) -> bool,
    ) -> Result<(), cage::Error> {
        let (returned, material) = self.take_returned_if(|relation| ready(&relation.state))?;
        drop(material);
        returned.retire(mode)
    }
}
