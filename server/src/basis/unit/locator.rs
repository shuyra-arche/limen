//! Exact observation of a resident Unit without retaining its execution.

use super::{Error, Pool, UnitId};
use crate::utils::sync::treaty::{TurnAccess, TurnPlan};

/// The original Unit owner, not a second lifecycle or a native stack lease.
/// A locator does not keep an ended Unit alive and cannot authorize execution.
#[derive(Clone, Copy)]
pub(crate) struct UnitLocator {
    owner: &'static dyn Locate,
    id: UnitId,
}

impl PartialEq for UnitLocator {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && core::ptr::addr_eq(self.owner, other.owner)
    }
}

impl Eq for UnitLocator {}

trait Locate: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn require_live(&self, held: &mut TurnAccess<'_>, id: UnitId) -> Result<(), Error>;
}

impl<B: Send + 'static, M: Send + 'static, S: Send + 'static> Locate for Pool<B, M, S> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.state).expect("original Unit owner");
    }

    fn require_live(&self, held: &mut TurnAccess<'_>, id: UnitId) -> Result<(), Error> {
        held.access(&self.state)
            .expect("original Unit protection")
            .require_live(id)
    }
}

impl<B: Send + 'static, M: Send + 'static, S: Send + 'static> Pool<B, M, S> {
    /// The caller still rechecks the exact live generation under protection.
    pub(crate) fn locator(&'static self, id: UnitId) -> Result<UnitLocator, Error> {
        if id.scope() != self.scope {
            return Err(Error::Gone);
        }
        Ok(UnitLocator { owner: self, id })
    }
}

impl UnitLocator {
    pub(crate) fn id(self) -> UnitId {
        self.id
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.owner.plan(plan);
    }

    pub(crate) fn require_live(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.owner.require_live(held, self.id)
    }
}
