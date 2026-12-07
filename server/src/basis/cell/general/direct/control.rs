//! The shared submission gate of a permanent direct-access consumer.
//! The worker retains execution, hardware and result custody independently.
/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());

use super::Error;
use crate::{
    basis::{
        cage::{Directory, ObjectSlot, Published},
        pend::{BranchRevoker, HoldingAccess, RootSupply},
    },
    metal::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Admission {
    Private,
    Open,
    Shut,
}

/// Embedded in the original worker; never reused for another consumer.
pub(crate) struct Control(TurnLock<Admission>);

/// The sole shared publication's admission duty. Native execution and
/// settlement remain with the independently retained original worker.
pub struct ControlOwner {
    control: &'static Control,
}

pub struct PublishedControl {
    control: &'static Control,
    object: Published<ControlOwner>,
}

/// Permission to submit to one exact original consumer.
#[derive(Clone, Copy)]
pub struct Permit(&'static Control);

impl Permit {
    pub(crate) fn admits(self, control: &Control) -> bool {
        core::ptr::eq(self.0, control)
    }
}

impl Control {
    pub(crate) const fn new() -> Self {
        Self(TurnLock::new(Admission::Private))
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0)
            .expect("original direct submission gate");
    }

    pub(crate) fn open_held(&self, held: &mut TurnAccess<'_>) -> bool {
        *held
            .access(&self.0)
            .expect("original direct submission gate")
            == Admission::Open
    }

    pub(crate) fn is_shut(&self) -> Result<bool, Error> {
        Ok(self.0.acquire(|state| *state == Admission::Shut)?)
    }

    pub(crate) fn shut(&self) -> Result<(), Error> {
        Ok(self.0.acquire(|state| *state = Admission::Shut)?)
    }

    /// Only the actual worker's trusted construction or native Owner calls
    /// this entrance. The shared custody and the one-way gate open together.
    pub(crate) fn publish_in(
        &'static self,
        directory: Directory<'_>,
        slot: &'static ObjectSlot<ControlOwner>,
        mode: TurnMode,
    ) -> Result<PublishedControl, Error> {
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        slot.plan_publication(directory, &mut plan);
        plan.acquire(mode, |held| {
            match *held
                .access(&self.0)
                .expect("original direct submission gate")
            {
                Admission::Private => {}
                Admission::Open => return Err(Error::Occupied),
                Admission::Shut => return Err(Error::Shut),
            }
            let object = slot.publish_with(directory, held, |_| {
                Ok::<_, crate::basis::cage::Error>(ControlOwner { control: self })
            })?;
            *held
                .access(&self.0)
                .expect("original direct submission gate") = Admission::Open;
            Ok(PublishedControl {
                control: self,
                object,
            })
        })?
    }
}

impl ControlOwner {
    /// The original admission duty survives the publication's detachment.
    pub fn shut(&self) -> Result<(), Error> {
        self.control.shut()
    }
}

impl PublishedControl {
    pub fn publication(&self) -> &Published<ControlOwner> {
        &self.object
    }

    pub fn issue(
        &self,
        supply: RootSupply<Permit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let origin = self.object.origin();
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.control.plan(&mut plan);
        origin.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            if !self.control.open_held(held) {
                return Err(Error::Shut);
            }
            Ok(supply.issue(held, origin, Permit(self.control), IssueSeal(()), |_, _| {})?)
        })?
    }
}

#[cfg(test)]
#[path = "../../../../../tests/basis/ordinary_ram/control_publication.rs"]
mod tests;
