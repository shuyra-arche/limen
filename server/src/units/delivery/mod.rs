//! Bounded Cage and Copy services for one receiving namespace.
//! A provision fixes the three distinct, non-derivable role roots and the
//! actual resources. No user-supplied number selects a Rust object.
mod capture;
mod history;
mod opening;
pub use opening::Opening;
mod receive;
mod request;
pub(in crate::units) mod startup;
use crate::{
    basis::{
        cage::{CageLocator, CageOwner, Published},
        copy::{MessageId, ProducerId, Queue, QueueId},
        pend::{
            self, HoldingAccess, PendPool,
            role::{Class, RolePermit, Target},
        },
    },
    cross::continuation::UnitPool,
    units::request::{self as route, Contract, Routes},
    utils::sync::treaty::TurnLock,
};
pub(crate) use capture::Command;
use history::Directory;
use limen_treaty::units::delivery::Identity;
pub(crate) use receive::Body;
pub use startup::{Peer, Startup};
type Role = HoldingAccess<RolePermit>;

/// A contended reaper keeps the original obligation for its next visit.
/// Keep servicing calls and returns in this pass. Other failures need the
/// dispatcher's attention, including on an idle or withdrawn Route.
fn reclaimed(step: Result<bool, impl Into<route::Error>>) -> Result<bool, route::DispatchError> {
    use crate::{
        basis::{cage::Error as Cage, pend::Error as Pend},
        utils::{allocator::treaty::pool::Error as Pool, sync::treaty::TurnAcquireError::Busy},
    };
    match step.map_err(Into::into) {
        Err(
            route::Error::Pend(Pend::Acquire(Busy) | Pend::Pool(Pool::Busy))
            | route::Error::Cage(Cage::Acquire(Busy) | Cage::Pool(Pool::Busy)),
        ) => Ok(false),
        other => other.map_err(Into::into),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Domain {
    Cage,
    Copy,
}

impl Domain {
    pub(super) fn other(self) -> Self {
        match self {
            Self::Cage => Self::Copy,
            Self::Copy => Self::Cage,
        }
    }
}

/// These are the original publications, not just their wire class numbers.
pub struct Roles {
    pub receive: Published<Target>,
    pub branch: Published<Target>,
    pub deliver: Published<Target>,
}

/// The trusted owner supplies a stable public identity for this exact target.
pub struct Subject {
    pub identity: Identity,
    pub class: Class,
    pub target: Published<Target>,
    pub records: &'static PendPool<RolePermit>,
}

#[derive(Clone, Copy)]
pub struct Messages<const N: usize> {
    pub identity: Identity,
    pub queue: &'static Queue<N>,
    pub id: QueueId,
    /// Owner-issued public identities, never machine addresses. The mapping
    /// must be stable and injective within this queue generation.
    pub identify: fn(MessageId, ProducerId) -> Option<(Identity, Identity)>,
}

/// R bounds active receive keys. H separately bounds each service's
/// outstanding delivery histories. Neither count changes the FIFO capacity.
pub struct Provider<const N: usize, const R: usize, const H: usize> {
    cage: Routes,
    copy: Routes,
    owner: CageLocator,
    roles: Roles,
    subject: Option<Subject>,
    messages: Option<Messages<N>>,
    opening: Option<Opening>,
    opened: TurnLock<Option<route::RouteAccess>>,
    receives: TurnLock<receive::Table<R>>,
    grants: Directory<H>,
    pulls: Directory<H>,
}

impl<const N: usize, const R: usize, const H: usize> Provider<N, R, H> {
    pub fn new(
        units: &'static UnitPool,
        owner: &CageOwner,
        roles: Roles,
        subject: Option<Subject>,
        messages: Option<Messages<N>>,
        opening: Option<Opening>,
    ) -> Result<Self, route::Error> {
        if R == 0
            || H == 0
            || subject.as_ref().is_some_and(|s| s.identity == [0, 0])
            || messages.as_ref().is_some_and(|q| q.identity == [0, 0])
        {
            return Err(route::Error::Denied);
        }
        Ok(Self {
            cage: Routes::new(units, Contract::Cage)?,
            copy: Routes::new(units, Contract::Copy)?,
            owner: owner.reference(),
            roles,
            subject,
            messages,
            opening,
            opened: TurnLock::new(None),
            receives: TurnLock::new(receive::Table::new()),
            grants: Directory::new(),
            pulls: Directory::new(),
        })
    }
    pub fn routes(&self, domain: Domain) -> &Routes {
        match domain {
            Domain::Cage => &self.cage,
            Domain::Copy => &self.copy,
        }
    }
    fn history(&self, domain: Domain) -> &Directory<H> {
        match domain {
            Domain::Cage => &self.grants,
            Domain::Copy => &self.pulls,
        }
    }
    /// Run independently of any user route, including during teardown.
    pub fn advance_history(&self, domain: Domain) -> Result<bool, pend::Error> {
        self.history(domain).advance()
    }
}
