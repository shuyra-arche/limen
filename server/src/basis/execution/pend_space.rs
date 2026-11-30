//! Coordinate current execution and local authorization effects in one Turn.

use crate::{
    basis::pend::{
        Error, LocalHandle, LocalReceive, PendSpaceRef, RootHolding, SpaceBindingRef, SpaceOwner,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::Current;

/// A trusted open-space owner or the original currently executing Unit.
/// Only the latter can use an already installed source during closure.
#[derive(Clone, Copy)]
pub struct SpaceSource<'current> {
    reference: PendSpaceRef,
    current: Option<&'current Current>,
}

impl Current {
    pub fn pend_space_source(&self) -> Result<Option<SpaceSource<'_>>, super::Error> {
        Ok(self.pend_space()?.map(|reference| SpaceSource {
            reference,
            current: Some(self),
        }))
    }
}

impl SpaceOwner {
    pub fn source(&self) -> SpaceSource<'_> {
        SpaceSource {
            reference: self.reference(),
            current: None,
        }
    }
}

impl SpaceSource<'_> {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        if let Some(current) = self.current {
            let _ = plan.insert(&current.execution.units);
        }
    }

    fn origin(self, held: &mut TurnAccess<'_>) -> Result<Option<SpaceBindingRef>, Error> {
        let Some(current) = self.current else {
            return Ok(None);
        };
        current.occupancy().map_err(|_| Error::Receiver)?;
        let units = held
            .access(&current.execution.units)
            .ok_or(Error::Protection)?;
        let (binding, _) = units.live(current.unit).map_err(|_| Error::Receiver)?;
        let space = binding.pend_space.as_ref().ok_or(Error::Receiver)?;
        if space.reference() != self.reference {
            return Err(Error::Receiver);
        }
        Ok(Some(space.proof()))
    }

    pub(crate) fn holding<Permit: Copy>(
        self,
        handle: LocalHandle,
    ) -> Result<RootHolding<Permit>, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let origin = self.origin(held)?;
            self.reference.holding(held, handle, origin)
        })?
    }

    pub(crate) fn check_holding<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        original: RootHolding<Permit>,
    ) -> Result<(), Error> {
        let origin = self.origin(held)?;
        if self.reference.holding(held, handle, origin)? != original {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    pub(crate) fn complete_transfer(self, held: &mut TurnAccess<'_>, handle: LocalHandle) {
        self.reference.complete_transfer(held, handle);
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
            release.settle(held, origin)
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
            self.reference.reserve_bound(held, binding)
        })?
    }

    pub fn receive_result(self, receive: LocalReceive) -> Result<Option<LocalHandle>, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(Error::Protection)?;
            self.reference.result_bound(held, binding, receive)
        })?
    }

    pub fn forget_receive(self, receive: LocalReceive) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(Error::Protection)?;
            self.reference.forget_bound(held, binding, receive)
        })?
    }
}
