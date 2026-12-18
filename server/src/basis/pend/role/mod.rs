//! A role is meaningful only at the particular publication its owner accepts.
//! Its class is a description, never a way to locate an issuer or a target.

use core::num::NonZeroU16;

use super::{BranchRevoker, DeliveryMode, Derivation, HoldingAccess, PendPool, RootRef};
use crate::{
    basis::cage::{Delivery, Error, LocalHandle, Published},
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

mod publication;
pub(in crate::basis) use publication::FoundingSeal;
pub use publication::Issuer;

pub(in crate::basis) struct DeriveSeal(());

/// Service roles exclude the reserved core namespace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Class {
    namespace: u16,
    kind: NonZeroU16,
}

impl Class {
    pub const RECEIVE: Self = Self {
        namespace: 0,
        kind: NonZeroU16::MIN,
    };
    pub const DELIVER: Self = Self {
        namespace: 0,
        kind: NonZeroU16::new(2).unwrap(),
    };
    pub const BRANCH: Self = Self {
        namespace: 0,
        kind: NonZeroU16::new(3).unwrap(),
    };
    pub fn new(namespace: u16, kind: u16) -> Option<Self> {
        Some(Self {
            namespace: NonZeroU16::new(namespace)?.get(),
            kind: NonZeroU16::new(kind)?,
        })
    }
}

/// Only distribution can narrow on a child. Neither class nor target changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limit {
    class: Class,
    distribution: u8,
}

impl Limit {
    pub const SHARE: u8 = 1;
    pub const DERIVE: u8 = 2;
    pub const TRANSFER: u8 = 4;

    pub fn new(class: Class, distribution: u8) -> Option<Self> {
        if class.namespace == 0 && distribution & Self::DERIVE != 0 {
            return None;
        }
        (distribution & !(Self::SHARE | Self::DERIVE | Self::TRANSFER) == 0).then_some(Self {
            class,
            distribution,
        })
    }

    pub(crate) fn class(self) -> Class {
        self.class
    }
    pub(crate) fn includes(self, requested: Self) -> bool {
        self.class == requested.class && requested.distribution & !self.distribution == 0
    }
}

/// The resident record carries the immutable class for this exact generation.
/// The service owner keeps its `Published<Target>` with the actual resource.
pub struct Target {
    class: Class,
}

/// The original root already identifies the issuer slot and its generation.
/// The class stays in the resident target and is checked under its Turn.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct RolePermit {
    origin: RootRef,
    distribution: u8,
}

impl Published<Target> {
    pub(crate) fn plan_role(&self, plan: &mut TurnPlan<'_, '_>) {
        self.plan_custody(plan);
    }

    pub(crate) fn deliver_role_held(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<RolePermit>,
        expected: Class,
        destination: Delivery,
        mode: DeliveryMode,
    ) -> Result<LocalHandle, Error> {
        let required = match mode {
            DeliveryMode::Share => Limit::SHARE,
            DeliveryMode::Transfer => Limit::TRANSFER,
        };
        if self.role_held(held, source, expected)?.distribution & required == 0 {
            return Err(Error::WrongAudience);
        }
        destination.deliver(held, source, mode)
    }

    /// Resolve the actual installation and all ancestors at the point of use.
    /// The caller must include the target custody and holding in this Turn.
    pub(crate) fn role_held(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<RolePermit>,
        expected: Class,
    ) -> Result<Limit, Error> {
        let permit = source.resolve(held)?;
        if permit.origin != self.origin() || self.resident(held)?.class != expected {
            return Err(Error::WrongAudience);
        }
        Ok(Limit {
            class: expected,
            distribution: permit.distribution,
        })
    }

    pub(crate) fn derive_role_held(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<RolePermit>,
        expected: Class,
        destination: Delivery,
        limit: Limit,
        records: &'static PendPool<RolePermit>,
    ) -> Result<(LocalHandle, BranchRevoker), Error> {
        let parent = self.role_held(held, source, expected)?;
        if parent.distribution & Limit::DERIVE == 0 || !parent.includes(limit) {
            return Err(Error::WrongAudience);
        }
        let child = RolePermit {
            origin: self.origin(),
            distribution: limit.distribution,
        };
        let proof = Derivation::new(held, source, child, DeriveSeal(()), |_, _| {});
        destination.derive(proof, records)
    }
}
