//! Recheck the Cage holding and both controllers in the same Turn as
//! the original Slot. The request retains consent across the two calls.
//! Only the Cell can accept the freeze.

use crate::{
    basis::{
        cage::{self, CageOwner, LocalHandle, LocalReceive},
        care::{CareId, CareMode, CareRequest, CareRequestId},
        hold::{self, Flat, FlatIssuer, FlatPermit, HeldAt, PAIR_MAINTENANCE_TURNS},
        pend::{self, DeliveryMode, HOLDING_PINS, HoldingAccess, Observe},
    },
    utils::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

use crate::cross::holding::{CAGE_AUTHORITY_TURNS, CageSource, HoldingSource, SourceError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Source(SourceError),
    Cage(cage::Error),
    Flat(hold::Error),
    Pend(pend::Error),
    Acquire(TurnAcquireError),
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<hold::Error> for Error {
    fn from(error: hold::Error) -> Self {
        Self::Flat(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl CareRequest {
    pub fn prepare_from_cage(
        &'static self,
        source: (CageSource<'_>, LocalHandle),
        flat: &Flat,
        expected: HeldAt,
        maintenance: CareMode,
        successor: HoldingAccess<FlatPermit, Observe>,
        mode: TurnMode,
    ) -> Result<CareRequestId, Error> {
        let source = HoldingSource::from(source).discover()?;
        let original = flat.prepare_slot(expected)?;
        let mut work = TurnWorkspace::<{ PAIR_MAINTENANCE_TURNS + 2 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        original.plan(&mut plan);
        source.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        self.plan(&mut plan);
        plan.acquire(mode, |held| {
            let current = source.holding(held)?;
            Ok(flat.offer_maintenance_held(
                original,
                held,
                maintenance,
                current,
                successor,
                self,
            )?)
        })?
    }
}

impl CareRequestId {
    pub fn begin_from_cage(
        self,
        source: (CageSource<'_>, LocalHandle),
        flat: &Flat,
        expected: HeldAt,
        mode: TurnMode,
    ) -> Result<CareId, Error> {
        let successor = self.ordinary_successor()?;
        let source = HoldingSource::from(source).discover()?;
        let original = flat.prepare_slot(expected)?;
        let mut work = TurnWorkspace::<{ PAIR_MAINTENANCE_TURNS + 2 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        original.plan(&mut plan);
        source.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        self.plan(&mut plan);
        plan.acquire(mode, |held| {
            let current = source.holding(held)?;
            Ok(flat.begin_maintenance_held(original, held, self, current, successor)?)
        })?
    }
}

impl FlatIssuer {
    pub fn share_maintenance_to_cage<'a>(
        &self,
        flat: &Flat,
        source: impl Into<HoldingSource<'a, FlatPermit>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive)?;
        let source = source.into().discover()?;
        let mut work = TurnWorkspace::<{ 1 + CAGE_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan_authority(&mut plan)?;
        delivery.plan(&mut plan);
        plan.acquire(mode, |held| {
            let source = source.holding(held)?;
            self.check_maintenance_delivery(flat, held, source)?;
            Ok(delivery.deliver(held, source, DeliveryMode::Share)?)
        })?
    }
}

#[cfg(test)]
#[path = "../tests/care/cage.rs"]
mod tests;
