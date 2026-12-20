//! A direct holding names its position. A Cage source also checks the
//! original handle and, when bound, the executing Unit. Discovery can
//! outlive dispatch. Only the joint Turn admits a captured holding.

pub mod queue;
mod receive;
pub mod role;
pub mod tick;
pub mod unit;

use crate::{
    basis::{
        cage::{self, BindingRef, CageLocator, CageOwner, LocalHandle},
        pend::{self, HOLDING_AUTHORITY_TURNS, HOLDING_TURNS, HoldingAccess},
        unit::{Error as UnitError, UnitId, UnitLocator},
    },
    cross::continuation::{self, Current, UnitPool},
    utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

// Only a bound source needs both additional Turns. Neither static
// position increases the number of pins along the original Pend chain.
const SOURCE_TURNS: usize = 2;
pub(crate) const CAGE_HOLDING_TURNS: usize = HOLDING_TURNS + SOURCE_TURNS;
pub(crate) const CAGE_AUTHORITY_TURNS: usize = HOLDING_AUTHORITY_TURNS + SOURCE_TURNS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceError {
    Protection,
    Acquire(TurnAcquireError),
    Cage(cage::Error),
    Pend(pend::Error),
    Unit(UnitError),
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

impl From<UnitError> for SourceError {
    fn from(error: UnitError) -> Self {
        Self::Unit(error)
    }
}

/// A trusted source for an operation that uses a Pend. Domain admission
/// still validates the resulting permit under the same Turn.
pub struct HoldingSource<'a, Permit: 'static>(Origin<'a, Permit>);

enum Origin<'a, Permit: 'static> {
    Direct(HoldingAccess<Permit>),
    Cage(CageSource<'a>, LocalHandle),
}

impl<Permit: Copy> From<HoldingAccess<Permit>> for HoldingSource<'_, Permit> {
    fn from(holding: HoldingAccess<Permit>) -> Self {
        Self(Origin::Direct(holding))
    }
}

impl<'a, Permit: Copy> From<(CageSource<'a>, LocalHandle)> for HoldingSource<'a, Permit> {
    fn from((cage, handle): (CageSource<'a>, LocalHandle)) -> Self {
        Self(Origin::Cage(cage, handle))
    }
}

/// A trusted open-space owner or the original currently executing Unit.
/// Only the latter can use an already installed source during closure.
#[derive(Clone, Copy)]
pub struct CageSource<'current>(CageOrigin<'current>);

#[derive(Clone, Copy)]
enum CageOrigin<'current> {
    Owner(&'current CageOwner),
    Bound {
        current: &'current Current,
        reference: CageLocator,
    },
}

impl<'owner> CageSource<'owner> {
    pub(in crate::cross) fn from_current(current: &'owner Current, reference: CageLocator) -> Self {
        Self(CageOrigin::Bound { current, reference })
    }

    pub fn from_owner(owner: &'owner CageOwner) -> Self {
        Self(CageOrigin::Owner(owner))
    }
}

impl CageSource<'_> {
    fn reference(self) -> CageLocator {
        match self.0 {
            CageOrigin::Owner(owner) => owner.reference(),
            CageOrigin::Bound { reference, .. } => reference,
        }
    }

    /// Resolve only through this trusted current Cage binding. The returned
    /// position still needs normal typed holding and Pend authorization.
    pub fn resolve_wire(
        self,
        word: limen_treaty::model::Handle,
    ) -> Result<LocalHandle, SourceError> {
        let mut workspace = TurnWorkspace::<SOURCE_TURNS>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Slow, |held| {
            let binding = self.origin(held)?;
            Ok::<_, SourceError>(self.reference().wire_handle(held, word, binding)?)
        })?
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.reference().plan(plan);
        if let CageOrigin::Bound { current, .. } = self.0 {
            plan.include(&current.source_unit().0.state);
        }
    }

    fn origin(self, held: &mut TurnAccess<'_>) -> Result<Option<BindingRef>, SourceError> {
        Ok(self.bound_unit(held)?.map(|unit| unit.binding))
    }

    fn bound_unit(self, held: &mut TurnAccess<'_>) -> Result<Option<BoundUnit>, SourceError> {
        match self.0 {
            CageOrigin::Owner(_) => Ok(None),
            CageOrigin::Bound { current, reference } => {
                // The original dispatcher issues Leave only after this stack gives
                // up its occupancy. Reacquire that machine evidence before checking
                // the exact live Unit and its Cage under their joint Turn.
                if !current.has_current_source() {
                    return Err(SourceError::Protection);
                }
                let (units, unit) = current.source_unit();
                let space = live_binding(held, units, unit)?;
                if space.reference() != reference {
                    return Err(cage::Error::StaleBinding.into());
                }
                Ok(Some(BoundUnit {
                    units,
                    unit,
                    binding: space.proof(),
                }))
            }
        }
    }

    /// Settle the exact holding even if its namespace or branch is closed.
    pub fn release(self, handle: LocalHandle, mode: TurnMode) -> Result<(), SourceError> {
        let release = self.reference().prepare_release(handle)?;
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        release.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let origin = self.origin(held)?;
            Ok(release.settle(held, origin)?)
        })?
    }
}

fn live_binding<'a>(
    held: &'a mut TurnAccess<'_>,
    units: &'static UnitPool,
    unit: UnitId,
) -> Result<&'a cage::Binding, SourceError> {
    let units = held.access(&units.state).ok_or(SourceError::Protection)?;
    let (binding, _) = units.live(unit)?;
    binding
        .cage
        .as_ref()
        .ok_or(SourceError::Cage(cage::Error::StaleBinding))
}

// Keep the issuing Unit and its exact binding. Reacquiring a later
// Current, even on the same processor, cannot replace this evidence.
struct BoundUnit {
    units: &'static UnitPool,
    unit: UnitId,
    binding: BindingRef,
}

struct CapturedCageSource {
    handle: LocalHandle,
    unit: Option<BoundUnit>,
}

/// A candidate for planning. The permit and its domain still need to
/// admit the operation after the original source has been rechecked.
pub(crate) struct Admission<Permit: 'static> {
    holding: HoldingAccess<Permit>,
    source: Option<CapturedCageSource>,
}

impl<'a, Permit: Copy> HoldingSource<'a, Permit> {
    pub(crate) fn discover(&self) -> Result<Admission<Permit>, SourceError> {
        let (cage, handle) = match self.0 {
            Origin::Direct(holding) => {
                return Ok(Admission {
                    holding,
                    source: None,
                });
            }
            Origin::Cage(cage, handle) => (cage, handle),
        };

        let mut workspace = TurnWorkspace::<SOURCE_TURNS>::new();
        let mut plan = workspace.plan();
        cage.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let unit = cage.bound_unit(held)?;
            let binding = unit.as_ref().map(|unit| unit.binding);
            // Check the trusted source before retaining the handle. Only
            // this equality lets later Turns recover the Cage from it.
            let holding = cage.reference().holding(held, handle, binding)?;
            Ok(Admission {
                holding,
                source: Some(CapturedCageSource { handle, unit }),
            })
        })?
    }
}

impl<Permit: Copy> Admission<Permit> {
    /// Capture only a weak identity for work that can outlive the caller.
    pub(in crate::cross) fn unit(&self) -> Result<Option<UnitLocator>, SourceError> {
        let Some(bound) = self.source.as_ref().and_then(|source| source.unit.as_ref()) else {
            return Ok(None);
        };
        Ok(Some(bound.units.locator(bound.unit)?))
    }

    /// Locate the candidate resource for planning. Final admission uses
    /// `holding` to revalidate the original bound Cage under the same Turn.
    pub(in crate::cross) fn candidate(&self) -> HoldingAccess<Permit> {
        self.holding
    }

    pub(in crate::cross) fn plan_cage(&self, plan: &mut TurnPlan<'_, '_>) {
        if let Some(source) = &self.source {
            source.handle.locator().plan(plan);
            if let Some(unit) = &source.unit {
                plan.include(&unit.units.state);
            }
        }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), SourceError> {
        self.plan_cage(plan);
        Ok(self.holding.plan(plan)?)
    }

    pub(crate) fn plan_authority(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), SourceError> {
        self.plan_cage(plan);
        Ok(self.holding.plan_authority(plan)?)
    }

    pub(crate) fn holding(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<HoldingAccess<Permit>, SourceError> {
        let Some(source) = &self.source else {
            return Ok(self.holding);
        };
        let binding = if let Some(unit) = &source.unit {
            let original = live_binding(held, unit.units, unit.unit)?.proof();
            if original != unit.binding {
                return Err(cage::Error::StaleBinding.into());
            }
            Some(original)
        } else {
            None
        };
        let cage = source.handle.locator();
        if cage.holding(held, source.handle, binding)? != self.holding {
            return Err(cage::Error::StaleHandle.into());
        }
        Ok(self.holding)
    }
}

impl Current {
    pub fn cage_source(&self) -> Result<Option<CageSource<'_>>, continuation::Error> {
        Ok(self
            .cage()?
            .map(|reference| CageSource::from_current(self, reference)))
    }

    /// Observe the original Cage of this freshly qualified running Unit.
    /// This location alone is not an accepted Holding or a permission.
    pub fn cage(&self) -> Result<Option<CageLocator>, continuation::Error> {
        let occupancy = self.occupancy()?;
        continuation::with_unit_room(self.units, self.room, |units, room| {
            room.check_occupied(occupancy)?;
            let (binding, _) = units.live(self.id())?;
            Ok(binding
                .cage
                .as_ref()
                .map(crate::basis::cage::Binding::reference))
        })
    }
}
