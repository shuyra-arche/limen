//! Coordinate current execution and local authorization effects in one Turn.

use crate::{
    basis::{
        cage::{self, CageBindingRef, CageOwner, CageRef, Cancel, LocalHandle, LocalReceive},
        pend::HoldingAccess,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{Current, Error};

/// A trusted open-space owner or the original currently executing Unit.
/// Only the latter can use an already installed source during closure.
#[derive(Clone, Copy)]
pub struct CageSource<'current> {
    reference: CageRef,
    current: Option<&'current Current>,
}

impl Current {
    pub fn cage_source(&self) -> Result<Option<CageSource<'_>>, super::Error> {
        Ok(self.cage()?.map(|reference| CageSource {
            reference,
            current: Some(self),
        }))
    }
}

impl<'owner> CageSource<'owner> {
    pub fn from_owner(owner: &'owner CageOwner) -> Self {
        Self {
            reference: owner.reference(),
            current: None,
        }
    }
}

impl CageSource<'_> {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        if let Some(current) = self.current {
            let _ = plan.insert(&current.execution.units);
        }
    }

    fn origin(self, held: &mut TurnAccess<'_>) -> Result<Option<CageBindingRef>, Error> {
        let Some(current) = self.current else {
            return Ok(None);
        };
        current.occupancy()?;
        let units = held
            .access(&current.execution.units)
            .ok_or(Error::Protection)?;
        let (binding, _) = units.live(current.unit)?;
        let space = binding
            .cage
            .as_ref()
            .ok_or(Error::Cage(cage::Error::StaleBinding))?;
        if space.reference() != self.reference {
            return Err(cage::Error::StaleBinding.into());
        }
        Ok(Some(space.proof()))
    }

    pub(crate) fn holding<Permit: Copy>(
        self,
        handle: LocalHandle,
    ) -> Result<HoldingAccess<Permit>, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let origin = self.origin(held)?;
            Ok(self.reference.holding(held, handle, origin)?)
        })?
    }

    pub(crate) fn check_holding<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        original: HoldingAccess<Permit>,
    ) -> Result<(), Error> {
        let origin = self.origin(held)?;
        if self.reference.holding(held, handle, origin)? != original {
            return Err(cage::Error::StaleHandle.into());
        }
        Ok(())
    }

    /// Settle the exact holding even if its namespace or branch is closed.
    pub fn release(self, handle: LocalHandle, mode: TurnMode) -> Result<(), Error> {
        let release = self.reference.prepare_release(handle)?;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        release.plan(&mut plan);
        plan.acquire(mode, |held| {
            let origin = self.origin(held)?;
            Ok(release.settle(held, origin)?)
        })?
    }

    /// Reserve for this exact Unit binding alone. A copied receive token
    /// confers no observation authority on another binding or the owner.
    pub fn reserve_receive(self) -> Result<LocalReceive, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(Error::Protection)?;
            Ok(self.reference.reserve_bound(held, binding)?)
        })?
    }

    pub fn receive_result(self, receive: LocalReceive) -> Result<Option<LocalHandle>, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(Error::Protection)?;
            Ok(self.reference.result_bound(held, binding, receive)?)
        })?
    }

    pub fn cancel_receive(self, receive: LocalReceive) -> Result<Cancel, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(Error::Protection)?;
            Ok(self.reference.cancel_bound(held, binding, receive)?)
        })?
    }

    pub fn forget_receive(self, receive: LocalReceive) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(Error::Protection)?;
            Ok(self.reference.forget_bound(held, binding, receive)?)
        })?
    }
}
