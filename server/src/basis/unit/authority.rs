//! Unit custody, authority issuance and external completion retention.

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());

use super::{End, Error, Pool, Records, UnitCustody, UnitId};
use crate::basis::pend::Derivation;
use crate::{
    basis::{
        cage::{Directory, ObjectSlot, Published},
        pend::{
            self, BranchRevoker, DeliveryMode, HOLDING_AUTHORITY_TURNS, HOLDING_PINS,
            HOLDING_TURNS, HoldingAccess, HoldingSlot, PendPool, RootSupply,
        },
    },
    utils::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitRights(u8);

impl UnitRights {
    pub const SUBMIT: Self = Self(1);
    pub const STOP: Self = Self(2);
    pub const INSPECT: Self = Self(4);
    pub const MEMBERS: Self = Self(8);
    pub const ADMIT_MEMBER: Self = Self(16);
    pub const ALL: Self = Self(31);

    pub const fn contains(self, right: Self) -> bool {
        self.covers(right)
    }

    pub const fn covers(self, required: Self) -> bool {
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
        records.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let original = source.resolve(held)?;
            if !original.rights.covers(rights) {
                return Err(PermitError::Rights);
            }
            let unit = original.unit;
            held.access(&self.state)
                .expect("Unit owner")
                .check_grant_capacity(unit, rights)?;
            let proof = Derivation::new(
                held,
                source,
                UnitPermit::new(unit, rights),
                DeriveSeal(()),
                |held, holding| {
                    if rights.contains(UnitRights::INSPECT) {
                        held.access(&self.state)
                            .expect("Unit owner")
                            .track_inspect(unit, holding);
                    }
                },
            );
            Ok(proof.commit(records, receiver)?)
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
        let mut workspace = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        source.plan_authority(&mut plan)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            if source.resolve(held)?.unit.scope() != self.scope {
                return Err(Error::Gone.into());
            }
            Ok(source.deliver(held, receiver, operation)?)
        })?
    }
}

/// Management and domain issuance delegated together by the original private Unit owner.
pub struct PublishedUnit {
    object: Published<UnitCustody>,
}

impl<B: 'static, M: 'static, S> Pool<B, M, S> {
    /// Transfer the original pool's private disposition into a Cage directory.
    pub fn publish_in(
        &self,
        unit: UnitId,
        home: Directory<'_>,
        object: &'static ObjectSlot<UnitCustody>,
        mode: TurnMode,
    ) -> Result<PublishedUnit, PermitError> {
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("Unit owner");
        object.plan_publication(home, &mut plan);
        plan.acquire(mode, |held| {
            let object = object.publish_with(home, held, |held| {
                let units = held.access(&self.state).expect("Unit owner");
                units.require_live(unit)?;
                let record = units.record(unit)?;
                if record.hosted {
                    return Err(Error::Custody.into());
                }
                record.hosted = true;
                Ok::<_, PermitError>(UnitCustody(unit))
            })?;
            Ok(PublishedUnit { object })
        })?
    }
}

impl PublishedUnit {
    pub fn publication(&self) -> &Published<UnitCustody> {
        &self.object
    }

    /// The original object, the exact live Unit and the receiver admit this grant together.
    pub fn issue_permit<B: 'static, M: 'static, S>(
        &self,
        pool: &Pool<B, M, S>,
        rights: UnitRights,
        supply: RootSupply<UnitPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<UnitPermit>, BranchRevoker), PermitError> {
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        self.object.plan_custody(&mut plan);
        self.object.origin().plan(&mut plan);
        plan.insert(&pool.state).expect("Unit owner");
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            let unit = self.object.resident(held)?.unit();
            let units = held.access(&pool.state).expect("Unit owner");
            units.require_live(unit)?;
            units.check_grant_capacity(unit, rights)?;
            Ok(supply.issue(
                held,
                self.object.origin(),
                UnitPermit::new(unit, rights),
                IssueSeal(()),
                |held, holding| {
                    if rights.contains(UnitRights::INSPECT) {
                        held.access(&pool.state)
                            .expect("Unit owner")
                            .track_inspect(unit, holding);
                    }
                },
            )?)
        })?
    }

    /// Consume an ended resident record while preserving any outstanding result-retention duty.
    pub fn reap<B: 'static, M: 'static, S>(
        &self,
        pool: &Pool<B, M, S>,
        mode: TurnMode,
    ) -> Result<End, Error> {
        let reap = || {
            let mut work = TurnWorkspace::<2>::new();
            let mut plan = work.plan();
            self.object.plan_custody(&mut plan);
            plan.insert(&pool.state).expect("Unit owner");
            plan.acquire(mode, |held| {
                let unit = self
                    .object
                    .resident(held)
                    .map_err(|_| Error::Custody)?
                    .unit();
                Ok::<_, Error>((
                    unit,
                    held.access(&pool.state).expect("Unit owner").reap(unit),
                ))
            })?
        };
        let (unit, result) = reap()?;
        if result == Err(Error::Inspected) {
            pool.collect_inspect(unit)?;
            return reap()?.1;
        }
        result
    }
}
