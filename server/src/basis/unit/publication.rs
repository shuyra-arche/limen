//! Original custody and direct roles of an already constructed live Unit.

use super::{End, Error, PermitError, Pool, UnitCustody, UnitId, UnitPermit, UnitRights};
use crate::{
    basis::{
        cage::{Directory, ObjectSlot, Published},
        pend::{BranchRevoker, DirectSlot, HoldingAccess},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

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
        receiver: &'static DirectSlot<UnitPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<UnitPermit>, BranchRevoker), PermitError> {
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        self.object.plan_custody(&mut plan);
        self.object.origin().plan(&mut plan);
        plan.insert(&pool.state).expect("Unit owner");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let unit = self.object.resident(held)?.unit();
            let units = held.access(&pool.state).expect("Unit owner");
            units.require_live(unit)?;
            units.check_grant_capacity(unit, rights)?;
            let result =
                self.object
                    .origin()
                    .issue(held, receiver, UnitPermit::new(unit, rights))?;
            if rights.contains(UnitRights::INSPECT) {
                held.access(&pool.state)
                    .expect("Unit owner")
                    .track_inspect(unit, result.0);
            }
            Ok(result)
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
