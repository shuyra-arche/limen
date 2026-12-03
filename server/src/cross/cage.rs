//! Coordinate current execution and local authorization effects in one Turn.

use crate::{
    basis::{
        cage::{
            self, CageBindingRef, CageOwner, CageRef, LocalHandle,
        },
        pend::{self, HoldingAccess},
    },
    metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

#[cfg(limen_target)]
use crate::basis::{
    cage::{CageBinding, Cancel, LocalReceive},
    unit::{self, UnitId},
};
#[cfg(limen_target)]
use super::execution::{Current, UnitPool};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceError {
    Protection,
    Acquire(TurnAcquireError),
    Cage(cage::Error),
    Pend(pend::Error),
    #[cfg(limen_target)]
    Unit(unit::Error),
}

impl From<TurnAcquireError> for SourceError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<cage::Error> for SourceError {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<pend::Error> for SourceError {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

#[cfg(limen_target)]
impl From<unit::Error> for SourceError {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}

/// A trusted open-space owner or the original currently executing Unit.
/// Only the latter can use an already installed source during closure.
#[derive(Clone, Copy)]
pub struct CageSource<'current>(Origin<'current>);

#[derive(Clone, Copy)]
enum Origin<'current> {
    Owner(&'current CageOwner),
    #[cfg(limen_target)]
    Bound {
        current: &'current Current,
        reference: CageRef,
    },
}

impl<'owner> CageSource<'owner> {
    #[cfg(limen_target)]
    pub(super) fn from_current(current: &'owner Current, reference: CageRef) -> Self {
        Self(Origin::Bound { current, reference })
    }

    pub fn from_owner(owner: &'owner CageOwner) -> Self {
        Self(Origin::Owner(owner))
    }
}

impl CageSource<'_> {
    fn reference(self) -> CageRef {
        match self.0 {
            Origin::Owner(owner) => owner.reference(),
            #[cfg(limen_target)]
            Origin::Bound { reference, .. } => reference,
        }
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.reference().plan(plan);
        #[cfg(limen_target)]
        if let Origin::Bound { current, .. } = self.0 {
            let _ = plan.insert(&current.source_unit().0.state);
        }
    }

    fn origin(self, _held: &mut TurnAccess<'_>) -> Result<Option<CageBindingRef>, SourceError> {
        match self.0 {
            Origin::Owner(_) => Ok(None),
            #[cfg(limen_target)]
            Origin::Bound { current, reference } => {
                // The original dispatcher issues Leave only after this stack gives
                // up its occupancy. Reacquire that machine evidence before checking
                // the exact live Unit and its Cage under their joint Turn.
                if !current.has_current_source() {
                    return Err(SourceError::Protection);
                }
                let (units, unit) = current.source_unit();
                let space = live_binding(_held, units, unit)?;
                if space.reference() != reference {
                    return Err(cage::Error::StaleBinding.into());
                }
                Ok(Some(space.proof()))
            }
        }
    }

    pub(crate) fn discover_holding<Permit: Copy>(
        self,
        handle: LocalHandle,
    ) -> Result<(HoldingAccess<Permit>, CapturedCageSource), SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let origin = self.origin(held)?;
            let holding = self.reference().holding(held, handle, origin)?;
            #[cfg(limen_target)]
            let unit = if let Origin::Bound { current, .. } = self.0 {
                let (units, unit) = current.source_unit();
                Some(BoundUnit {
                    units,
                    unit,
                    binding: origin.ok_or(SourceError::Protection)?,
                })
            } else {
                None
            };
            Ok((
                holding,
                CapturedCageSource {
                    reference: self.reference(),
                    handle,
                    #[cfg(limen_target)]
                    unit,
                },
            ))
        })?
    }

    /// Settle the exact holding even if its namespace or branch is closed.
    pub fn release(self, handle: LocalHandle, mode: TurnMode) -> Result<(), SourceError> {
        let release = self.reference().prepare_release(handle)?;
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
    #[cfg(limen_target)]
    pub fn reserve_receive(self) -> Result<LocalReceive, SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().reserve_bound(held, binding)?)
        })?
    }

    #[cfg(limen_target)]
    pub fn receive_result(self, receive: LocalReceive) -> Result<Option<LocalHandle>, SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().result_bound(held, binding, receive)?)
        })?
    }

    #[cfg(limen_target)]
    pub fn cancel_receive(self, receive: LocalReceive) -> Result<Cancel, SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().cancel_bound(held, binding, receive)?)
        })?
    }

    #[cfg(limen_target)]
    pub fn forget_receive(self, receive: LocalReceive) -> Result<(), SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().forget_bound(held, binding, receive)?)
        })?
    }
}

#[cfg(limen_target)]
fn live_binding<'a>(
    held: &'a mut TurnAccess<'_>,
    units: &'static UnitPool,
    unit: UnitId,
) -> Result<&'a CageBinding, SourceError> {
    let units = held.access(&units.state).ok_or(SourceError::Protection)?;
    let (binding, _) = units.live(unit)?;
    binding
        .cage
        .as_ref()
        .ok_or(SourceError::Cage(cage::Error::StaleBinding))
}

#[cfg(limen_target)]
struct BoundUnit {
    units: &'static UnitPool,
    unit: UnitId,
    binding: CageBindingRef,
}

/// Exact original identity discovered under the issuing Unit's Current.
/// A later worker must still prove that this Unit and binding are live.
pub(crate) struct CapturedCageSource {
    reference: CageRef,
    handle: LocalHandle,
    #[cfg(limen_target)]
    unit: Option<BoundUnit>,
}

impl CapturedCageSource {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.reference.plan(plan);
        #[cfg(limen_target)]
        if let Some(unit) = &self.unit {
            let _ = plan.insert(&unit.units.state);
        }
    }

    pub(crate) fn check<Permit: Copy>(
        &self,
        held: &mut TurnAccess<'_>,
        original: HoldingAccess<Permit>,
    ) -> Result<(), SourceError> {
        #[cfg(limen_target)]
        let origin = if let Some(unit) = &self.unit {
            let binding = live_binding(held, unit.units, unit.unit)?.proof();
            if binding != unit.binding {
                return Err(cage::Error::StaleBinding.into());
            }
            Some(binding)
        } else {
            None
        };
        #[cfg(not(limen_target))]
        let origin = None;
        if self.reference.holding(held, self.handle, origin)? != original {
            return Err(cage::Error::StaleHandle.into());
        }
        Ok(())
    }
}
