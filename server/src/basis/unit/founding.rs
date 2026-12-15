//! Initial Unit rights delivered together to their exact, reserved Cage slots.

use super::{Pool, UnitCustody, UnitId, UnitPermit, UnitRights};
use crate::{
    basis::{
        cage::{
            self, CageOwner, Directory, DirectoryAppointment, INITIAL_LIMIT, InitialDelivery,
            InitialReceive, ObjectSlot, Published,
        },
        pend::{self, BranchRevoker, PendPool},
    },
    utils::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnLock, TurnPlan},
    },
};
use core::ptr;

pub(in crate::basis) struct FoundingSeal(());

/// The issuer's independent receipt position. It owns no Pend material
/// and exists only for grants whose revoker must be collected separately.
pub struct UnitRevocationSlot(TurnLock<Issuer>);

struct Issuer {
    generation: Option<Generation>,
    state: ReceiptState,
}

enum ReceiptState {
    Vacant,
    Appointed,
    Ready(BranchRevoker),
}

impl UnitRevocationSlot {
    pub const fn new() -> Self {
        Self(TurnLock::new(Issuer {
            generation: None,
            state: ReceiptState::Vacant,
        }))
    }

    fn appoint(&'static self) -> Result<Appointment, IssueError> {
        self.0
            .acquire(|issuer| {
                if matches!(issuer.state, ReceiptState::Ready(_)) {
                    return Err(IssueError::ReceiptUnavailable);
                }
                let generation =
                    Generation::next(issuer.generation).ok_or(IssueError::IdentityExhausted)?;
                issuer.generation = Some(generation);
                issuer.state = ReceiptState::Appointed;
                Ok(Appointment {
                    slot: self,
                    generation,
                })
            })
            .map_err(pend::Error::from)?
    }
}

impl Default for UnitRevocationSlot {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
struct Appointment {
    slot: &'static UnitRevocationSlot,
    generation: Generation,
}

impl PartialEq for Appointment {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.slot, other.slot) && self.generation == other.generation
    }
}

impl Eq for Appointment {}

impl Appointment {
    fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.slot.0);
    }

    fn check(self, held: &mut TurnAccess<'_>) -> Result<(), IssueError> {
        let issuer = held.access(&self.slot.0).ok_or(pend::Error::Protection)?;
        if issuer.generation != Some(self.generation)
            || !matches!(issuer.state, ReceiptState::Appointed)
        {
            return Err(IssueError::ReceiptUnavailable);
        }
        Ok(())
    }

    fn publish(self, held: &mut TurnAccess<'_>, revoker: BranchRevoker) {
        self.check(held).expect("preflighted issuer appointment");
        held.access(&self.slot.0).expect("protected issuer").state = ReceiptState::Ready(revoker);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IssueError {
    Capacity,
    IdentityExhausted,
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

/// One initial role appointed by the trusted constructor. Its Cage
/// reserves the actual receiving position; the group supplies the records.
#[derive(Clone, Copy)]
pub struct UnitGrant {
    destination: InitialDelivery,
    rights: UnitRights,
    issuer: Option<Appointment>,
}

impl PartialEq for UnitGrant {
    fn eq(&self, other: &Self) -> bool {
        self.destination == other.destination
            && self.rights == other.rights
            && self.issuer == other.issuer
    }
}

impl Eq for UnitGrant {}

impl UnitGrant {
    pub fn new(
        owner: &CageOwner,
        receivers: UnitReceivers,
        position: usize,
    ) -> Result<Self, IssueError> {
        let rights = receivers
            .rights
            .get(position)
            .copied()
            .flatten()
            .ok_or(IssueError::Incomplete)?;
        let destination = owner.initial_delivery(receivers.receive, position)?;
        Ok(Self {
            destination,
            rights,
            issuer: None,
        })
    }

    /// Keep a private revoker receipt separate from the actual grant supply.
    /// A new appointment supersedes an unpublished appointment of this slot.
    pub fn revocable(
        slot: &'static UnitRevocationSlot,
        owner: &CageOwner,
        receivers: UnitReceivers,
        position: usize,
    ) -> Result<(Self, UnitRevocationReceipt), IssueError> {
        let mut grant = Self::new(owner, receivers, position)?;
        let issuer = slot.appoint()?;
        grant.issuer = Some(issuer);
        Ok((grant, UnitRevocationReceipt(issuer)))
    }
}

/// Private, non-retaining claim for one issuer's revoker. The Cage holding
/// and creation receipt confer no access to this endpoint.
pub struct UnitRevocationReceipt(Appointment);

impl UnitRevocationReceipt {
    /// Collect exactly once; no replay or reuse of the slot creates a revoker.
    pub fn take(&self) -> Result<BranchRevoker, IssueError> {
        self.0
            .slot
            .0
            .acquire(|issuer| {
                if issuer.generation != Some(self.0.generation)
                    || !matches!(issuer.state, ReceiptState::Ready(_))
                {
                    return Err(IssueError::ReceiptUnavailable);
                }
                let ReceiptState::Ready(revoker) =
                    core::mem::replace(&mut issuer.state, ReceiptState::Vacant)
                else {
                    unreachable!("matched receipt");
                };
                Ok(revoker)
            })
            .map_err(pend::Error::from)?
    }
}

/// Maximum number of founding grants carried by one creation request. This
/// bounds the request and its Turn workspace independently of result retention.
const INITIAL_GRANTS: usize = INITIAL_LIMIT;

/// Each grant needs its target Cage and at most one independent issuer receipt.
/// Publication adds one shared record pool, home, optional parent Origin,
/// custody and original Origin.
pub(crate) const ISSUE_TURNS: usize = 2 * INITIAL_GRANTS + 5;

#[derive(Clone, Copy)]
pub struct UnitIssues {
    home: DirectoryAppointment,
    supervised: bool,
    object: &'static ObjectSlot<UnitCustody>,
    supply: &'static PendPool<UnitPermit>,
    grants: [Option<UnitGrant>; INITIAL_GRANTS],
}

impl PartialEq for UnitIssues {
    fn eq(&self, other: &Self) -> bool {
        self.home == other.home
            && self.supervised == other.supervised
            && ptr::eq(self.object, other.object)
            && ptr::eq(self.supply, other.supply)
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
        supply: &'static PendPool<UnitPermit>,
        grants: [UnitGrant; N],
    ) -> Result<Self, IssueError> {
        let mut issues = Self::new(supervisor.directory(), object, supply, grants)?;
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
        supply: &'static PendPool<UnitPermit>,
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
                prior.destination == grant.destination
                    || match (prior.issuer, grant.issuer) {
                        (Some(prior), Some(next)) => ptr::eq(prior.slot, next.slot),
                        _ => false,
                    }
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
            supply,
            grants: positions,
        })
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.object.plan_publication(self.home.directory(), plan);
        self.supply.plan_publication(plan);
        for grant in self.grants.iter().flatten() {
            if let Some(issuer) = grant.issuer {
                issuer.plan(plan);
            }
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
        self.supply
            .check_publications(held, self.grants.iter().flatten().count())?;
        for grant in self.grants.iter().flatten() {
            if let Some(issuer) = grant.issuer {
                issuer.check(held)?;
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
        // The actual shared supply was preflighted for the entire group in
        // check(), under this same Turn. Confirm it before consuming any
        // Unit material. The domain callback cannot spend this Pend supply.
        self.supply
            .check_publications(held, self.grants.iter().flatten().count())
            .map_err(cage::Error::from)?;
        // The ancestor's directory gate can close independently of the held
        // object locks. Perform its final admission before consuming the Unit.
        let (published, (unit, receipt)) = self.object.publish_group(
            self.home.directory(),
            held,
            self.grants.iter().flatten().count(),
            |held, _| commit(held),
            |held, group, _, (unit, receipt)| {
                held.access(&pool.state)
                    .expect("Unit owner")
                    .unit(unit)
                    .expect("published Unit")
                    .delegate()
                    .expect("newly published Unit in pool custody");
                for grant in self.grants.iter().flatten() {
                    let (holding, revoker) = grant.destination.issue_root(
                        held,
                        self.supply,
                        UnitPermit::new(unit, grant.rights),
                        group,
                    );
                    if let Some(issuer) = grant.issuer {
                        issuer.publish(held, revoker);
                    }
                    if grant.rights.contains(UnitRights::INSPECT) {
                        held.access(&pool.state)
                            .expect("published Unit")
                            .track_inspect(unit, holding);
                    }
                }
                for grant in self.grants.iter().flatten() {
                    if grant.destination.first() {
                        grant.destination.publish_receipt(held, group);
                    }
                }
                (UnitCustody(unit), (unit, receipt))
            },
            FoundingSeal(()),
        )?;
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
