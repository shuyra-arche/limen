//! One Pend joins a branch node and the permit supplied by its domain.
//! Root issuance installs the first holding in the same Turn as the Origin
//! index. Branch owns child publication and revocation. Holding owns moves,
//! additional shares and release. The pool supplies and reclaims records.

mod branch;
mod dependency;
mod founding;
mod holding;
pub mod initial;
mod location;
mod observation;
pub mod pair;
mod reference;
pub mod role;
mod root;
mod supply;
pub(super) use location::PendLocator;
pub use root::RootIndex;
pub(super) use root::{DistributionGate, Root, RootRef};

pub(crate) use branch::MAX_DEPTH;
pub use branch::SweepProgress;
pub(crate) use branch::UseTarget;
pub(crate) use branch::{Discovery, PreparedUse};
pub use branch::{EdgeMaterial, Sweep};
pub(crate) use branch::{RegisteredUse, Registration};
pub use dependency::BranchRevoker;
pub(super) use dependency::Derivation;
pub(crate) use dependency::{AUTHORITY_TURNS, CHAIN_TURNS};
pub(super) use founding::Founding;
pub(crate) use holding::PreparedPosition;
pub(crate) use holding::{DeliveryMode, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS};
pub use holding::{HoldingAccess, HoldingSlot};
pub(super) use holding::{HoldingOwner, HoldingPosition, Position, PositionSeal};
pub use location::{PendId, PendPool};
pub use observation::ShutPermit;
pub(super) use observation::{DeriveSeal, IssueSeal};
pub(crate) use observation::{
    PreparedShutObservation, ShutBranch, ShutObservation, ShutObservationLocator,
};
pub(crate) use reference::WeakGrant;
pub(super) use reference::{HoldingIdentity, PendRef};
pub use reference::{Observe, RecordObservation, StorageBorrow};
pub use supply::{PooledRecord, RecordCursor, RecordDiscovery, RetirementProgress};

use crate::basis::qualification::{Issue, Private, Receive};
use crate::utils::{
    allocator::treaty as allocator,
    sync::treaty::{TurnAccess, TurnAcquireError, TurnPlan},
};
use dependency::{Node, Source};

/// One typed authorization record. Its common node and domain authority are
/// constructed and reclaimed together in the original supplier's storage.
pub struct Pend<Permit> {
    node: Node,
    permit: Permit,
}

impl<Permit: Copy> Pend<Permit> {
    fn new(locator: PendLocator, permit: &Permit, ancestry: Source) -> Self {
        Self {
            node: Node::new(locator, ancestry),
            permit: *permit,
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/record.rs"]
mod record_tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Receiver,
    Installed,
    Revoked,
    DistributionClosed,
    Exhausted,
    IdentityExhausted,
    OrdinalExhausted,
    Capacity,
    References,
    Protection,
    Source(allocator::Error),
    Acquire(TurnAcquireError),
    Pool(allocator::pool::Error),
}

impl From<allocator::Error> for Error {
    fn from(error: allocator::Error) -> Self {
        Self::Source(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

/// Independent supply and receive appointments for a root grant.
/// Only the original domain issuer may publish through this appointment.
pub struct RootSupply<Permit: 'static> {
    records: &'static PendPool<Permit>,
    receiver: &'static HoldingSlot<Permit>,
}

impl<Permit: Copy + Send + Sync> RootSupply<Permit> {
    pub const fn new(
        records: &'static PendPool<Permit>,
        receiver: &'static HoldingSlot<Permit>,
    ) -> Self {
        Self { records, receiver }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.records.plan_publication(plan);
        self.receiver.plan(plan);
    }

    pub(in crate::basis) fn issue(
        self,
        held: &mut TurnAccess<'_>,
        origin: RootRef,
        permit: Permit,
        _seal: impl Issue<Permit>,
        finish: impl FnOnce(&mut TurnAccess<'_>, HoldingAccess<Permit>),
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let index = origin.prepare_issue(held)?;
        let result = self.install(held, origin, index, permit)?;
        finish(held, result.0);
        Ok(result)
    }

    /// Check the exact typed receiver and record supply without publishing.
    pub(in crate::basis) fn preflight(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.receiver.prepare(held)?.check::<Permit>(held)?;
        self.records.check_publications(held, 1)
    }

    /// Raw installation is only available inside Pend, where the Origin index
    /// is updated as part of the same publication.
    fn install(
        self,
        held: &mut TurnAccess<'_>,
        origin: RootRef,
        index: usize,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = self.receiver.prepare(held)?;
        self.records.issue_at(held, receiver, permit, origin, index)
    }
}

impl RootRef {
    pub(in crate::basis) fn issue_received<Permit: Copy + Send + Sync>(
        self,
        held: &mut TurnAccess<'_>,
        supply: &'static PendPool<Permit>,
        receiver: PreparedPosition,
        permit: Permit,
        _issuer: impl Issue<Permit>,
        _receiver: impl Receive,
    ) -> Result<HoldingAccess<Permit>, Error> {
        let index = self.prepare_issue(held)?;
        Ok(supply.issue_at(held, receiver, permit, self, index)?.0)
    }
}

impl<Permit: Copy + Send + Sync> PendPool<Permit> {
    fn issue_at(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
        origin: RootRef,
        index: usize,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        receiver.check::<Permit>(held)?;
        self.publish_dependency(
            held,
            receiver,
            permit,
            Source::Origin(origin),
            |held, root| {
                origin.attach(held, root, index);
                BranchRevoker::issued(root)
            },
        )
    }

    /// A private domain owns the lifetime of the exact root, not its
    /// backing record. The caller preflights the actual typed supply and
    /// the receiving position before publishing the joint delivery.
    pub(in crate::basis) fn issue_private_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
        _seal: impl Private<Permit>,
    ) -> Result<PendLocator, Error> {
        self.install_private(held, receiver, permit)
    }

    fn install_private(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
    ) -> Result<PendLocator, Error> {
        receiver.check::<Permit>(held)?;
        let (_, reference) = self.publish_record(held, &permit, Source::Private)?;
        let original = reference.locator();
        receiver.install::<Permit>(held, reference.into_holding());
        Ok(original)
    }
}
