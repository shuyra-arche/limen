//! Initial Unit rights delivered together to their exact, reserved Cage slots.

use super::{INSPECT_BRANCHES, Pool, UnitId, UnitPermit, UnitRights};
use crate::{
    basis::{
        cage::{self, CageOwner, Delivery, LocalReceive},
        pend::{self, RecordSlot},
    },
    metal::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::ptr;

/// One prepaid resident founding branch, reusable after Pend permits reuse.
pub struct UnitGrantRoot(RecordSlot<UnitPermit>);

impl UnitGrantRoot {
    pub const fn new() -> Self {
        Self(RecordSlot::new())
    }
}

impl Default for UnitGrantRoot {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IssueError {
    Capacity,
    Conflict,
    MissingStop,
    Pend(pend::Error),
    Cage(cage::Error),
}

impl From<pend::Error> for IssueError {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<cage::Error> for IssueError {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}

/// One initial role appointed by the trusted constructor. Its Cage reserved
/// the actual receiver and its issuer supplied the original resident root.
#[derive(Clone, Copy)]
pub struct UnitGrant {
    root: &'static UnitGrantRoot,
    generation: Generation,
    destination: Delivery,
    rights: UnitRights,
}

impl PartialEq for UnitGrant {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.root, other.root)
            && self.generation == other.generation
            && self.destination == other.destination
            && self.rights == other.rights
    }
}

impl Eq for UnitGrant {}

impl UnitGrant {
    pub fn new(
        root: &'static UnitGrantRoot,
        owner: &CageOwner,
        receive: LocalReceive,
        rights: UnitRights,
    ) -> Result<Self, IssueError> {
        let destination = owner.delivery(receive)?;
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        root.0.plan(&mut plan);
        let generation = plan
            .acquire(TurnMode::Fast, |held| root.0.resident_root_generation(held))
            .map_err(pend::Error::from)??;
        Ok(Self {
            root,
            generation,
            destination,
            rights,
        })
    }
}

/// At most one distinct Cage and resident Pend Turn per promised receiver.
pub(crate) const ISSUE_TURNS: usize = 2 * INSPECT_BRANCHES;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct UnitIssues {
    grants: [Option<UnitGrant>; INSPECT_BRANCHES],
}

impl UnitIssues {
    pub fn new<const N: usize>(grants: [UnitGrant; N]) -> Result<Self, IssueError> {
        if N == 0 || N > INSPECT_BRANCHES {
            return Err(IssueError::Capacity);
        }
        if grants
            .iter()
            .any(|grant| grant.rights.contains(UnitRights::SUBMIT))
            && !grants
                .iter()
                .any(|grant| grant.rights.contains(UnitRights::STOP))
        {
            return Err(IssueError::MissingStop);
        }
        for (index, grant) in grants.iter().enumerate() {
            if grants[..index].iter().any(|prior| {
                ptr::eq(prior.root, grant.root)
                    || prior.destination.same_destination(&grant.destination)
            }) {
                return Err(IssueError::Conflict);
            }
        }
        let mut positions = [const { None }; INSPECT_BRANCHES];
        for (slot, grant) in positions.iter_mut().zip(grants) {
            *slot = Some(grant);
        }
        Ok(Self { grants: positions })
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        for grant in self.grants.iter().flatten() {
            grant.root.0.plan(plan);
            grant.destination.plan(plan);
        }
    }

    /// Check the entire immutable bundle before committing the Unit or any
    /// one receipt. Its freshly published Unit provides one inspect position
    /// for each possible distinct grant in this group.
    pub(crate) fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), IssueError> {
        for grant in self.grants.iter().flatten() {
            if grant.root.0.resident_root_generation(held)? != grant.generation {
                return Err(IssueError::Pend(pend::Error::Receiver));
            }
            grant.destination.check(held)?;
        }
        Ok(())
    }

    pub(crate) fn publish<B: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
        pool: &Pool<B>,
        unit: UnitId,
    ) {
        for grant in self.grants.iter().flatten() {
            let holding = grant
                .destination
                .issue_root(held, &grant.root.0, UnitPermit::new(unit, grant.rights))
                .expect("preflighted resident Unit grant and receiver");
            if grant.rights.contains(UnitRights::INSPECT) {
                held.access(&pool.state)
                    .expect("published Unit")
                    .track_inspect(unit, holding);
            }
        }
    }
}
