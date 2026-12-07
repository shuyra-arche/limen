//! Distribution of the original Copy grant, ordered with queue admission.

use super::{Error, Queue};
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        copy::{Permit, Rights},
        pend::{self, BranchRevoker, DeliveryMode, HoldingAccess, HoldingSlot, PendPool},
    },
    cross::{
        HoldingSource,
        holding::{CAGE_AUTHORITY_TURNS, CAGE_HOLDING_TURNS},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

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
            let destination = receiver.prepare(held)?;
            Ok(holding.deliver_to(held, destination, delivery)?)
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
