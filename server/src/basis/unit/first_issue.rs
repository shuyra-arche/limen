//! Initial Unit rights delivered together to their exact, reserved Cage slots.

use super::{KernelPool, UnitId, UnitPermit, UnitRights};
use crate::{
    basis::{
        cage::{self, CageOwner, Delivery, LocalReceive},
        pend::{self, BranchRevoker, RecordStorage},
    },
    metal::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::ptr;

/// One prepaid resident founding branch, reusable after Pend permits reuse.
pub struct UnitGrantRoot(RecordStorage<UnitPermit, Issuer>);

struct Issuer {
    last: Option<Generation>,
    ready: Option<(Generation, BranchRevoker)>,
}

impl UnitGrantRoot {
    pub const fn new() -> Self {
        Self(RecordStorage::resident(Issuer {
            last: None,
            ready: None,
        }))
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
    ReceiptUnavailable,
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
    issuer: Option<Generation>,
}

impl PartialEq for UnitGrant {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.root, other.root)
            && self.generation == other.generation
            && self.destination == other.destination
            && self.rights == other.rights
            && self.issuer == other.issuer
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
        Self::prepare(root, owner, receive, rights, false)
    }

    /// Keep the private receipt at the issuer when delegating the grant terms
    /// to the constructor. Only a successful publication makes it collectible.
    pub fn revocable(
        root: &'static UnitGrantRoot,
        owner: &CageOwner,
        receive: LocalReceive,
        rights: UnitRights,
    ) -> Result<(Self, UnitRevocationReceipt), IssueError> {
        let grant = Self::prepare(root, owner, receive, rights, true)?;
        let receipt = UnitRevocationReceipt {
            root,
            offer: grant.issuer.expect("revocable grant"),
        };
        Ok((grant, receipt))
    }

    fn prepare(
        root: &'static UnitGrantRoot,
        owner: &CageOwner,
        receive: LocalReceive,
        rights: UnitRights,
        revocable: bool,
    ) -> Result<Self, IssueError> {
        let destination = owner.delivery(receive)?;
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        root.0.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let generation = root.0.resident_root_generation(held)?;
            let issuer = root.0.issuer(held);
            if issuer.ready.is_some() {
                return Err(IssueError::ReceiptUnavailable);
            }
            let offer = if revocable {
                // Two appointments to the same unchanged receiver/record still
                // have independent issuer receipts if one publication fails.
                let next = Generation::next(issuer.last).ok_or(pend::Error::Exhausted)?;
                issuer.last = Some(next);
                Some(next)
            } else {
                None
            };
            Ok(Self {
                root,
                generation,
                destination,
                rights,
                issuer: offer,
            })
        })
        .map_err(pend::Error::from)?
    }
}

/// Private, non-retaining claim for one issuer's revoker. The Cage holding
/// and creation receipt confer no access to this endpoint.
pub struct UnitRevocationReceipt {
    root: &'static UnitGrantRoot,
    offer: Generation,
}

impl UnitRevocationReceipt {
    /// Collect the exact revoker once, independently of the receiver's
    /// custody, the creation request and any other grant in the group.
    pub fn take(&self) -> Result<BranchRevoker, IssueError> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        self.root.0.plan(&mut plan);
        plan.acquire(TurnMode::Slow, |held| {
            let ready = &mut self.root.0.issuer(held).ready;
            if ready.as_ref().is_none_or(|(offer, _)| *offer != self.offer) {
                return Err(IssueError::ReceiptUnavailable);
            }
            Ok(ready.take().expect("matched original receipt").1)
        })
        .map_err(pend::Error::from)?
    }
}

/// Maximum number of founding grants carried by one creation request. This
/// bounds the request and its Turn workspace independently of result retention.
const INITIAL_GRANTS: usize = 4;

/// At most one distinct Cage and resident Pend Turn per promised receiver.
pub(crate) const ISSUE_TURNS: usize = 2 * INITIAL_GRANTS;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct UnitIssues {
    grants: [Option<UnitGrant>; INITIAL_GRANTS],
}

impl UnitIssues {
    pub fn new<const N: usize>(grants: [UnitGrant; N]) -> Result<Self, IssueError> {
        if N == 0 || N > INITIAL_GRANTS {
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
        let mut positions = [const { None }; INITIAL_GRANTS];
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
    /// one receipt. The constructor separately checks the exact candidate's
    /// inspection supply with `check_capacity` under this same Turn.
    pub(crate) fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), IssueError> {
        for grant in self.grants.iter().flatten() {
            if grant.root.0.issuer(held).ready.is_some() {
                return Err(IssueError::ReceiptUnavailable);
            }
            if grant.root.0.resident_root_generation(held)? != grant.generation {
                return Err(IssueError::Pend(pend::Error::Receiver));
            }
            grant.destination.check(held)?;
        }
        Ok(())
    }

    /// Reserve no resource: validate the exact vacant or prepared candidate's
    /// independent inspection quota before any founding receipt is published.
    pub(crate) fn check_capacity<B: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
        pool: &KernelPool<B>,
        candidate: UnitId,
    ) -> Result<(), super::Error> {
        let required = self
            .grants
            .iter()
            .flatten()
            .filter(|grant| grant.rights.contains(UnitRights::INSPECT))
            .count();
        held.access(&pool.state)
            .expect("candidate Unit owner")
            .check_initial_inspect(candidate, required)
    }

    pub(crate) fn publish<B: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
        pool: &KernelPool<B>,
        unit: UnitId,
    ) {
        for grant in self.grants.iter().flatten() {
            let (holding, revoker) = grant
                .destination
                .issue_root(held, &grant.root.0, UnitPermit::new(unit, grant.rights))
                .expect("preflighted resident Unit grant and receiver");
            if let Some(offer) = grant.issuer {
                grant.root.0.issuer(held).ready = Some((offer, revoker));
            }
            if grant.rights.contains(UnitRights::INSPECT) {
                held.access(&pool.state)
                    .expect("published Unit")
                    .track_inspect(unit, holding);
            }
        }
    }
}
