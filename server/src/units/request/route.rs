//! A provider's namespace, resident request and prepaid return custody.
use super::{Error, record};
use crate::{
    basis::{
        cage,
        pend::{self, BranchRevoker, PendPool, pair},
        unit::ExecutionBindingId,
    },
    utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

pub type Grant = pair::Grant<Route>;
pub type RouteSlot = pair::Slot<Route>;
pub(crate) type RouteRef = pair::Reference<Route>;
pub(crate) type PreparedRoute<'a> = pair::Prepared<'a, Route>;

/// Each provider receives a namespace once. This counter contains no
/// provider locations, authority, or reverse lookup.
static NAMESPACES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RouteId {
    provider: NonZeroU64,
    ordinal: NonZeroU64,
}

impl RouteId {
    pub fn words(self) -> [u64; 2] {
        [self.ordinal.get(), self.provider.get()]
    }
}

pub(crate) struct Provision {
    namespace: NonZeroU64,
    ordinal: TurnLock<u64>,
}

impl Provision {
    pub(crate) fn new() -> Result<Self, Error> {
        let previous = NAMESPACES
            .try_update(Relaxed, Relaxed, |value| value.checked_add(1))
            .map_err(|_| Error::IdentityExhausted)?;
        Ok(Self {
            namespace: NonZeroU64::new(previous + 1).expect("nonzero namespace"),
            ordinal: TurnLock::new(0),
        })
    }

    pub(in crate::units) fn namespace(&self) -> u64 {
        self.namespace.get()
    }
    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        let _ = plan.insert(&self.ordinal);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Contract {
    Execution = limen_treaty::units::execution::CONTRACT as isize,
    Interrupt = limen_treaty::units::communication::interrupt::CONTRACT as isize,
    Sign = limen_treaty::units::communication::sign::CONTRACT as isize,
}

pub struct Route {
    pub(super) id: RouteId,
    pub(super) open: bool,
    pub(crate) contract: Contract,
    pub(super) inspect: bool,
    pub(super) requests: record::Slot,
}

pub struct RouteAccess {
    id: RouteId,
    owner: pair::Owner<Route>,
    pub route_revoker: BranchRevoker,
    pub receipt_revoker: BranchRevoker,
}

impl RouteAccess {
    pub fn id(&self) -> RouteId {
        self.id
    }

    pub fn revoke(&self, mode: TurnMode) -> Result<(), Error> {
        Ok(self.owner.publication().revoke(mode)?)
    }

    pub fn advance(&self, mode: TurnMode) -> Result<cage::ObjectProgress, Error> {
        Ok(self.owner.publication().advance(mode)?)
    }

    pub fn discover_root(
        &self,
        records: &'static PendPool<Grant>,
        cursor: &mut pend::RecordCursor,
        budget: usize,
    ) -> Result<pend::RecordDiscovery<Grant>, Error> {
        Ok(self
            .owner
            .publication()
            .discover_root(records, cursor, budget)?)
    }

    /// Called only after the exact route has detached; a parked original
    /// Call continues to own its reserved record after authority revocation.
    pub fn retire(&self, mode: TurnMode) -> Result<(), Error> {
        Ok(self.owner.retire_if(mode, |route| !route.owes_work())?)
    }

    /// Stop new admissible use without revoking the independent receipt.
    pub fn shut(&self, mode: TurnMode) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        self.owner.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.owner.update(held, |route| route.open = false)?;
            Ok(())
        })?
    }
}

impl pair::Prepared<'_, Route> {
    pub(crate) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        provider: &Provision,
        binding: ExecutionBindingId,
        contract: Contract,
        inspect: bool,
    ) -> Result<(RouteAccess, Option<BranchRevoker>), Error> {
        let last = *held.access(&provider.ordinal).ok_or(Error::Protection)?;
        let founded = self.found(held, binding, || {
            let ordinal = last.checked_add(1).ok_or(Error::IdentityExhausted)?;
            let id = RouteId {
                provider: provider.namespace,
                ordinal: NonZeroU64::new(ordinal).expect("nonzero route ordinal"),
            };
            let route = Route {
                id,
                open: true,
                contract,
                inspect,
                requests: record::Slot::EMPTY,
            };
            Ok::<_, Error>((route, id))
        })?;
        let id = founded.result;
        *held.access(&provider.ordinal).expect("protected provider") = id.ordinal.get();
        let route = RouteAccess {
            id,
            owner: founded.owner,
            route_revoker: founded.route,
            receipt_revoker: founded.receipt,
        };
        Ok((route, founded.observer))
    }
}

impl RouteAccess {
    pub(crate) fn plan_call(&self, plan: &mut TurnPlan<'_, '_>) {
        self.owner.plan(plan);
    }

    pub(crate) fn work<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
        owner: &Provision,
    ) -> Result<&'a mut Route, Error> {
        if self.id.provider != owner.namespace {
            return Err(Error::Denied);
        }
        Ok(self.owner.retained(held)?)
    }

    pub(crate) fn matches_grant(&self, grant: Grant) -> bool {
        self.owner.holds(grant)
    }

    pub(crate) fn matches_route(&self, candidate: RouteRef) -> bool {
        self.owner.matches(candidate)
    }
}

impl Contract {
    pub(crate) fn capture(
        self,
        request: &limen_treaty::routing::Request,
    ) -> Result<record::Operation, limen_treaty::units::RegisterError> {
        use limen_treaty::units::{communication::sign::Wait, execution::Submit};
        match self {
            Self::Execution => {
                Submit::capture(request).map(|submit| record::Operation::Submit(submit.0))
            }
            Self::Interrupt => {
                limen_treaty::units::communication::interrupt::Operation::capture(request)
                    .map(record::Operation::Interrupt)
            }
            Self::Sign => Wait::capture(request).map(|wait| record::Operation::SignWait(wait.0)),
        }
    }
}
