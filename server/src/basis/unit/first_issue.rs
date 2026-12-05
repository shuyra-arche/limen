//! Initial Unit rights delivered together to their exact, reserved Cage slots.

use super::{Pool, UnitCustody, UnitId, UnitPermit, UnitRights};
use crate::{
    basis::{
        cage::{
            self, CageOwner, Directory, DirectoryAppointment, INITIAL_LIMIT, InitialDelivery,
            InitialReceive, ObjectSlot, Published,
        },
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
    /// Return this exact founding position after its last holding and reference settle.
    pub fn reclaim(&'static self, mode: TurnMode) -> Result<(), IssueError> {
        Ok(self.0.reclaim_origin_root(mode)?)
    }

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
    Incomplete,
    MissingStop,
    IndependentStop,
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

/// The receiver's exact ordered Unit rights for one Initial result.
#[derive(Clone, Copy)]
pub struct UnitReceivers {
    receive: InitialReceive,
    rights: [Option<UnitRights>; INITIAL_LIMIT],
}

impl UnitReceivers {
    pub fn reserve(owner: &CageOwner, roles: &[UnitRights]) -> Result<Self, IssueError> {
        let receive = owner.reserve_initial(roles.len())?;
        let mut rights = [None; INITIAL_LIMIT];
        for (slot, role) in rights.iter_mut().zip(roles) {
            *slot = Some(*role);
        }
        Ok(Self { receive, rights })
    }

    pub fn receipt(self) -> InitialReceive {
        self.receive
    }
}

/// One initial role appointed by the trusted constructor. Its Cage reserved
/// the actual receiver and its issuer supplied the original resident root.
#[derive(Clone, Copy)]
pub struct UnitGrant {
    root: &'static UnitGrantRoot,
    generation: Generation,
    destination: InitialDelivery,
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
        receivers: UnitReceivers,
        position: usize,
    ) -> Result<Self, IssueError> {
        Self::prepare(root, owner, receivers, position, false)
    }

    /// Keep the private receipt at the issuer when delegating the grant terms
    /// to the constructor. Only a successful publication makes it collectible.
    pub fn revocable(
        root: &'static UnitGrantRoot,
        owner: &CageOwner,
        receivers: UnitReceivers,
        position: usize,
    ) -> Result<(Self, UnitRevocationReceipt), IssueError> {
        let grant = Self::prepare(root, owner, receivers, position, true)?;
        let receipt = UnitRevocationReceipt {
            root,
            offer: grant.issuer.expect("revocable grant"),
        };
        Ok((grant, receipt))
    }

    fn prepare(
        root: &'static UnitGrantRoot,
        owner: &CageOwner,
        receivers: UnitReceivers,
        position: usize,
        revocable: bool,
    ) -> Result<Self, IssueError> {
        let rights = receivers
            .rights
            .get(position)
            .copied()
            .flatten()
            .ok_or(IssueError::Incomplete)?;
        let destination = owner.initial_delivery(receivers.receive, position)?;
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
const INITIAL_GRANTS: usize = INITIAL_LIMIT;

/// Each grant needs its target Cage and Pend. Publication adds its home, optional
/// parent Origin, custody and original Origin.
pub(crate) const ISSUE_TURNS: usize = 2 * INITIAL_GRANTS + 4;

#[derive(Clone, Copy)]
pub struct UnitIssues {
    home: DirectoryAppointment,
    supervised: bool,
    object: &'static ObjectSlot<UnitCustody>,
    grants: [Option<UnitGrant>; INITIAL_GRANTS],
}

impl PartialEq for UnitIssues {
    fn eq(&self, other: &Self) -> bool {
        self.home == other.home
            && self.supervised == other.supervised
            && ptr::eq(self.object, other.object)
            && self.grants == other.grants
    }
}
impl Eq for UnitIssues {}

/// The original request holds this handoff until the designated manager collects it.
pub(crate) struct UnitPublication {
    pub(crate) object: Published<UnitCustody>,
    supervised: bool,
}

impl UnitPublication {
    pub(crate) fn collectible(&self, manager: Option<&CageOwner>) -> bool {
        !self.supervised || manager.is_some_and(|owner| self.object.owned_by(owner))
    }
}

impl UnitIssues {
    /// The STOP supervisor provides the original home. Submitting audiences can
    /// close their own Cages or revoke their grants without losing this STOP.
    pub fn supervised<const N: usize>(
        supervisor: &CageOwner,
        object: &'static ObjectSlot<UnitCustody>,
        grants: [UnitGrant; N],
    ) -> Result<Self, IssueError> {
        let mut issues = Self::new(supervisor.directory(), object, grants)?;
        if !grants.iter().any(|grant| {
            grant.destination.belongs_to(supervisor)
                && grant.rights.contains(UnitRights::STOP)
                && grant.issuer.is_none()
        }) {
            return Err(IssueError::IndependentStop);
        }
        issues.supervised = true;
        Ok(issues)
    }

    pub fn new<const N: usize>(
        home: Directory<'_>,
        object: &'static ObjectSlot<UnitCustody>,
        grants: [UnitGrant; N],
    ) -> Result<Self, IssueError> {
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
                ptr::eq(prior.root, grant.root) || prior.destination == grant.destination
            }) {
                return Err(IssueError::Conflict);
            }
            let supplied = grants
                .iter()
                .filter(|part| part.destination.receive() == grant.destination.receive())
                .count();
            if supplied != grant.destination.count() {
                return Err(IssueError::Incomplete);
            }
        }
        let mut positions = [const { None }; INITIAL_GRANTS];
        for (slot, grant) in positions.iter_mut().zip(grants) {
            *slot = Some(grant);
        }
        Ok(Self {
            home: home.appoint(),
            supervised: false,
            object,
            grants: positions,
        })
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.object.plan_publication(self.home.directory(), plan);
        for grant in self.grants.iter().flatten() {
            grant.root.0.plan(plan);
            grant.destination.plan(plan);
        }
    }

    /// Check the entire immutable bundle before committing the Unit or any
    /// one receipt. The constructor separately checks the exact candidate's
    /// inspection supply with `check_capacity` under this same Turn.
    pub(crate) fn check(&self, held: &mut TurnAccess<'_>) -> Result<(), IssueError> {
        self.object.check_publication(
            self.home.directory(),
            held,
            self.grants.iter().flatten().count(),
        )?;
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
    pub(crate) fn check_capacity<B: 'static, M: 'static, S>(
        &self,
        held: &mut TurnAccess<'_>,
        pool: &Pool<B, M, S>,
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

    pub(crate) fn publish_with<B: 'static, M: 'static, S, R, E: From<cage::Error>>(
        &self,
        held: &mut TurnAccess<'_>,
        pool: &Pool<B, M, S>,
        commit: impl FnOnce(&mut TurnAccess<'_>) -> Result<(UnitId, R), E>,
    ) -> Result<(UnitId, R, UnitPublication), E> {
        // The ancestor's directory gate can close independently of the held
        // object locks. Perform its final admission before consuming the Unit.
        let (published, (unit, receipt)) = self.object.publish_group(
            self.home.directory(),
            held,
            self.grants.iter().flatten().count(),
            |held, _| {
                let (unit, receipt) = commit(held)?;
                Ok::<_, E>((UnitCustody(unit), (unit, receipt)))
            },
        )?;
        held.access(&pool.state)
            .expect("Unit owner")
            .record(unit)
            .expect("published Unit")
            .hosted = true;
        for (index, grant) in self.grants.iter().flatten().enumerate() {
            let (holding, revoker) = grant
                .destination
                .issue_root(
                    held,
                    &grant.root.0,
                    UnitPermit::new(unit, grant.rights),
                    published.origin(),
                )
                .expect("preflighted resident Unit grant and receiver");
            published.origin().attach_initial(held, holding, index);
            if let Some(offer) = grant.issuer {
                grant.root.0.issuer(held).ready = Some((offer, revoker));
            }
            if grant.rights.contains(UnitRights::INSPECT) {
                held.access(&pool.state)
                    .expect("published Unit")
                    .track_inspect(unit, holding);
            }
        }
        for grant in self.grants.iter().flatten() {
            if grant.destination.first() {
                grant.destination.publish_receipt(held);
            }
        }
        Ok((
            unit,
            receipt,
            UnitPublication {
                object: published,
                supervised: self.supervised,
            },
        ))
    }
}
