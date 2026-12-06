//! Held Unit authority and external retention of an exact completion record.

use super::{Error, Pool, Records, UnitId};
use crate::{
    basis::pend::{
        self, BranchRevoker, DeliveryMode, DerivationSupply, HOLDING_PINS, HOLDING_TURNS,
        HoldingAccess, HoldingSlot, PendPool,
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
    Cage(crate::basis::cage::Error),
}

impl From<crate::basis::cage::Error> for PermitError {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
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

impl<B: 'static, M: 'static, S> Records<B, M, S> {
    pub(super) fn check_grant_capacity(
        &mut self,
        unit: UnitId,
        rights: UnitRights,
    ) -> Result<(), Error> {
        let inspection = &self.record(unit)?.inspection;
        if rights.contains(UnitRights::INSPECT) && inspection.available() == 0 {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    /// The constructor preflighted an inspection position for each distinct
    /// INSPECT branch and published the corresponding Pend under this Turn.
    pub(crate) fn track_inspect(&mut self, unit: UnitId, holding: HoldingAccess<UnitPermit>) {
        self.record(unit)
            .expect("published Unit")
            .inspection
            .track(holding);
    }
}

impl<B: 'static, M: 'static, S> Pool<B, M, S> {
    pub fn derive_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        records: &'static PendPool<UnitPermit>,
        receiver: &'static HoldingSlot<UnitPermit>,
        rights: UnitRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<UnitPermit>, BranchRevoker), PermitError> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Unit owner");
        source.plan(&mut plan)?;
        let supply = DerivationSupply::Pool(records);
        supply.plan(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let original = source.resolve(held)?;
            if !original.rights.contains(rights) {
                return Err(PermitError::Rights);
            }
            let unit = original.unit;
            held.access(&self.state)
                .expect("Unit owner")
                .check_grant_capacity(unit, rights)?;
            let receiver = receiver.prepare(held)?;
            let result = supply.derive(source, held, receiver, UnitPermit::new(unit, rights))?;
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
        receiver: &'static HoldingSlot<UnitPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<UnitPermit>, PermitError> {
        self.deliver_permit(source, receiver, DeliveryMode::Share, mode)
    }

    pub fn transfer_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        receiver: &'static HoldingSlot<UnitPermit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<UnitPermit>, PermitError> {
        self.deliver_permit(source, receiver, DeliveryMode::Transfer, mode)
    }

    fn deliver_permit(
        &self,
        source: HoldingAccess<UnitPermit>,
        receiver: &'static HoldingSlot<UnitPermit>,
        operation: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<UnitPermit>, PermitError> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        source.plan(&mut plan)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            if source.resolve(held)?.unit.scope() != self.scope {
                return Err(Error::Gone.into());
            }
            let receiver = receiver.prepare(held)?;
            Ok(source.deliver_to(held, receiver, operation)?)
        })?
    }
}
