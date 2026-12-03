//! Held Unit authority and external retention of an exact completion record.

use super::{Error, Pool, UnitId, Units};
use crate::{
    basis::{
        pend::{
            self, BranchRevoker, DeliveryMode, DirectSlot, HOLDING_TURNS, HoldingAccess, WeakGrant,
        },
        sign::UnitObservation,
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitRights(u8);

impl UnitRights {
    pub const SUBMIT: Self = Self(1);
    pub const STOP: Self = Self(2);
    pub const INSPECT: Self = Self(4);
    pub const MEMBERS: Self = Self(8);
    pub const ADMIT_MEMBER: Self = Self(16);
    pub const ALL: Self = Self(31);

    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitPermit {
    unit: UnitId,
    rights: UnitRights,
}

impl UnitPermit {
    pub(crate) fn new(unit: UnitId, rights: UnitRights) -> Self {
        Self { unit, rights }
    }

    pub fn unit(self) -> UnitId {
        self.unit
    }

    pub fn rights(self) -> UnitRights {
        self.rights
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PermitError {
    Unit(Error),
    Pend(pend::Error),
    Rights,
}

impl From<Error> for PermitError {
    fn from(error: Error) -> Self {
        Self::Unit(error)
    }
}

impl From<pend::Error> for PermitError {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<TurnAcquireError> for PermitError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Unit(error.into())
    }
}

pub(crate) const INSPECT_BRANCHES: usize = 4;

/// Each distinct INSPECT branch consumes one position. Sharing or transferring
/// a holding on that branch carries the same retained Unit result. An accepted
/// observation has its own lifetime if every external holding is released.
pub(super) struct Inspection {
    grants: [Option<WeakGrant<UnitPermit>>; INSPECT_BRANCHES],
    pub(super) observation: Option<UnitObservation>,
}

impl Inspection {
    pub(super) const EMPTY: Self = Self {
        grants: [None; INSPECT_BRANCHES],
        observation: None,
    };

    pub(super) fn retained(&self) -> bool {
        self.observation.is_some() || self.grants.iter().any(Option::is_some)
    }
}

impl<B: 'static> Units<B> {
    fn check_grant_capacity(&mut self, unit: UnitId, rights: UnitRights) -> Result<(), Error> {
        let inspection = &self.record(unit)?.inspection;
        if rights.contains(UnitRights::INSPECT) && inspection.grants.iter().all(Option::is_some) {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    /// The constructor preflighted an inspection position for each distinct
    /// INSPECT branch and published the corresponding Pend under this Turn.
    pub(crate) fn track_inspect(&mut self, unit: UnitId, holding: HoldingAccess<UnitPermit>) {
        let grants = &mut self.record(unit).expect("published Unit").inspection.grants;
        let position = grants
            .iter_mut()
            .find(|grant| grant.is_none())
            .expect("prepaid INSPECT branch");
        *position = Some(WeakGrant::new(holding));
    }
}

impl<B: 'static> Pool<B> {
    /// Remove terminal INSPECT grants, including released or revoked parents
    /// whose local positions have since moved. A derived branch with any
    /// valid holding continues to retain its own result.
    pub fn collect_inspect(&self, unit: UnitId) -> Result<(), Error> {
        let grants = self
            .state
            .acquire(|units| Ok::<_, Error>(units.record(unit)?.inspection.grants))??;
        for (index, grant) in grants.into_iter().enumerate() {
            let Some(grant) = grant else { continue };
            if grant.retains().map_err(Error::Inspection)? {
                continue;
            }
            self.state.acquire(|units| {
                let original = &mut units.record(unit)?.inspection.grants[index];
                if *original == Some(grant) {
                    *original = None;
                }
                Ok::<_, Error>(())
            })??;
        }
        Ok(())
    }

    /// Appoint a fresh root holding from the trusted Unit pool. Each branch
    /// carrying INSPECT reserves its result retention before it becomes usable.
    pub fn issue_permit(
        &self,
        unit: UnitId,
        rights: UnitRights,
        receiver: &'static DirectSlot<UnitPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<UnitPermit>, BranchRevoker), PermitError> {
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Unit owner");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let units = held.access(&self.state).expect("Unit owner");
            units.live(unit)?;
            units.check_grant_capacity(unit, rights)?;
            let result = receiver.publish(held, UnitPermit::new(unit, rights))?;
            if rights.contains(UnitRights::INSPECT) {
                held.access(&self.state)
                    .expect("Unit owner")
                    .track_inspect(unit, result.0);
            }
            Ok(result)
        })?
    }

    pub fn derive_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        receiver: &'static DirectSlot<UnitPermit>,
        rights: UnitRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<UnitPermit>, BranchRevoker), PermitError> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Unit owner");
        source.plan(&mut plan)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let original = source.resolve(held)?;
            if !original.rights.contains(rights) {
                return Err(PermitError::Rights);
            }
            let unit = original.unit;
            held.access(&self.state)
                .expect("Unit owner")
                .check_grant_capacity(unit, rights)?;
            let result = receiver.derive(held, source, UnitPermit::new(unit, rights))?;
            if rights.contains(UnitRights::INSPECT) {
                held.access(&self.state)
                    .expect("Unit owner")
                    .track_inspect(unit, result.0);
            }
            Ok(result)
        })?
    }

    pub fn share_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        receiver: &'static DirectSlot<UnitPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<UnitPermit>, PermitError> {
        self.deliver_permit(source, receiver, DeliveryMode::Share, mode)
    }

    pub fn transfer_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        receiver: &'static DirectSlot<UnitPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<UnitPermit>, PermitError> {
        self.deliver_permit(source, receiver, DeliveryMode::Transfer, mode)
    }

    fn deliver_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        receiver: &'static DirectSlot<UnitPermit>,
        operation: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<UnitPermit>, PermitError> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
        let mut plan = workspace.plan();
        source.plan(&mut plan)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            if source.resolve(held)?.unit.scope() != self.scope {
                return Err(Error::Gone.into());
            }
            Ok(source.deliver(held, receiver, operation)?)
        })?
    }
}
