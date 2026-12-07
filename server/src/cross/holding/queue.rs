//! Distribution of the original Copy grant, ordered with queue admission.

use super::{CAGE_AUTHORITY_TURNS, CAGE_HOLDING_TURNS, HoldingSource, SourceError};
use crate::{
    basis::{
        cage::{self, CageOwner, LocalHandle, LocalReceive},
        copy::{self, Permit, Queue, Rights},
        pend::{self, BranchRevoker, DeliveryMode, HoldingAccess, HoldingSlot, PendPool},
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Copy(copy::Error),
    Cage(cage::Error),
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<copy::Error> for Error {
    fn from(error: copy::Error) -> Self {
        Self::Copy(error)
    }
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Copy(copy::Error::Pend(error))
    }
}

impl<const N: usize> Queue<N> {
    pub fn derive_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, Permit>>,
        pool: &'static PendPool<Permit>,
        receiver: &'static HoldingSlot<Permit>,
        rights: Rights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let source = source.into().discover()?;
        let mut work = TurnWorkspace::<{ 3 + CAGE_HOLDING_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let holding = source.holding(held)?;
            Ok(self.derive_held(held, holding, pool, receiver, rights)?)
        })?
    }

    pub fn share_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, Permit>>,
        receiver: &'static HoldingSlot<Permit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<Permit>, Error> {
        self.deliver_direct(source.into(), receiver, DeliveryMode::Share, mode)
    }

    pub fn transfer_permit<'a>(
        &self,
        source: impl Into<HoldingSource<'a, Permit>>,
        receiver: &'static HoldingSlot<Permit>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<Permit>, Error> {
        self.deliver_direct(source.into(), receiver, DeliveryMode::Transfer, mode)
    }

    fn deliver_direct(
        &self,
        source: HoldingSource<'_, Permit>,
        receiver: &'static HoldingSlot<Permit>,
        delivery: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<Permit>, Error> {
        let source = source.discover()?;
        let mut work = TurnWorkspace::<{ 2 + CAGE_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan_authority(&mut plan)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let holding = source.holding(held)?;
            self.check_distribution(held, holding)?;
            Ok(holding.deliver(held, receiver, delivery)?)
        })?
    }

    pub fn share_permit_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, Permit>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_to_cage(source.into(), owner, receive, DeliveryMode::Share, mode)
    }

    pub fn transfer_permit_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, Permit>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_to_cage(source.into(), owner, receive, DeliveryMode::Transfer, mode)
    }

    fn deliver_to_cage(
        &self,
        source: HoldingSource<'_, Permit>,
        owner: &CageOwner,
        receive: LocalReceive,
        delivery: DeliveryMode,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let source = source.discover()?;
        let destination = owner.delivery(receive)?;
        let mut work = TurnWorkspace::<{ 2 + CAGE_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan_authority(&mut plan)?;
        destination.plan(&mut plan);
        plan.acquire(mode, |held| {
            let holding = source.holding(held)?;
            self.check_distribution(held, holding)?;
            Ok(destination.deliver(held, holding, delivery)?)
        })?
    }
}
