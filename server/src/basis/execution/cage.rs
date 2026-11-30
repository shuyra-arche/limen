//! Coordinate current execution and local authorization effects in one Turn.

use crate::{
    basis::{
        cage::{
            self, CageBinding, CageBindingRef, CageOwner, CageRef, Cancel, LocalHandle,
            LocalReceive,
        },
        pend::HoldingAccess,
        unit::UnitId,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{Current, Error, Execution};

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
        let space = live_binding(held, current.execution, current.unit)?;
        if space.reference() != self.reference {
            return Err(cage::Error::StaleBinding.into());
        }
        Ok(Some(space.proof()))
    }

    pub(crate) fn discover_holding<Permit: Copy>(
        self,
        handle: LocalHandle,
    ) -> Result<(HoldingAccess<Permit>, CapturedCageSource), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let origin = self.origin(held)?;
            let holding = self.reference.holding(held, handle, origin)?;
            let unit = if let Some(current) = self.current {
                Some(BoundUnit {
                    execution: current.execution,
                    unit: current.unit,
                    binding: origin.ok_or(Error::Protection)?,
                })
            } else {
                None
            };
            Ok((
                holding,
                CapturedCageSource {
                    reference: self.reference,
                    handle,
                    unit,
                },
            ))
        })?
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

fn live_binding<'a>(
    held: &'a mut TurnAccess<'_>,
    execution: &'static Execution,
    unit: UnitId,
) -> Result<&'a CageBinding, Error> {
    let units = held.access(&execution.units).ok_or(Error::Protection)?;
    let (binding, _) = units.live(unit)?;
    binding
        .cage
        .as_ref()
        .ok_or(Error::Cage(cage::Error::StaleBinding))
}

struct BoundUnit {
    execution: &'static Execution,
    unit: UnitId,
    binding: CageBindingRef,
}

/// Exact original identity discovered under the issuing Unit's Current.
/// A later worker must still prove that this Unit and binding are live.
pub(crate) struct CapturedCageSource {
    reference: CageRef,
    handle: LocalHandle,
    unit: Option<BoundUnit>,
}

impl CapturedCageSource {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        if let Some(unit) = &self.unit {
            let _ = plan.insert(&unit.execution.units);
        }
    }

    pub(crate) fn check<Permit: Copy>(
        &self,
        held: &mut TurnAccess<'_>,
        original: HoldingAccess<Permit>,
    ) -> Result<(), Error> {
        let origin = if let Some(unit) = &self.unit {
            let binding = live_binding(held, unit.execution, unit.unit)?.proof();
            if binding != unit.binding {
                return Err(cage::Error::StaleBinding.into());
            }
            Some(binding)
        } else {
            None
        };
        if self.reference.holding(held, self.handle, origin)? != original {
            return Err(cage::Error::StaleHandle.into());
        }
        Ok(())
    }
}
