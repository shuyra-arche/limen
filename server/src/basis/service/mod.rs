//! Resident service relationships. The publishing provider owns the route
//! and issuance; installed grants are only references to this relationship.

mod request;
pub(crate) use request::{
    AdmittedWait, Decision, History, Incoming, Observed, Operation, RecallWait, Rejection,
    WaitTarget,
};

use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use crate::{
    basis::{
        cage::{self, CageOwner, InitialDelivery, InitialReceive, ObjectSlot, Published},
        pend::{self, BranchRevoker, PendPool, RootRef},
        unit::{self, ExecutionBindingId},
    },
    utils::sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Cage(cage::Error),
    Pend(pend::Error),
    Unit(unit::Error),
    Denied,
    Protection,
    IdentityExhausted,
    Unsupported,
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}
impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}
impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}
impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}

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

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        let _ = plan.insert(&self.ordinal);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Contract {
    Execution = limen_treaty::units::execution::CONTRACT as isize,
    Sign = limen_treaty::units::communication::sign::CONTRACT as isize,
}

pub(crate) struct Route {
    id: RouteId,
    origin: ExecutionBindingId,
    open: bool,
    pub(crate) contract: Contract,
    inspect: bool,
    requests: request::Slot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiptRights(u8);

impl ReceiptRights {
    pub const STATUS: Self = Self(1);
    pub const FULL: Self = Self(7);
}

/// Two sealed roles of one founding group. Sharing the record supply does
/// not make a Receipt usable at a Route position or vice versa.
#[derive(Clone, Copy)]
pub struct Grant {
    reference: RouteRef,
    role: Role,
}

#[derive(Clone, Copy)]
enum Role {
    Route,
    Receipt {
        rights: ReceiptRights,
        audience: ExecutionBindingId,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct RouteRef {
    storage: &'static ObjectSlot<Route>,
    origin: RootRef,
}

impl PartialEq for RouteRef {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self.storage, other.storage) && self.origin == other.origin
    }
}

impl Grant {
    pub(crate) fn request_route(self) -> Result<RouteRef, Error> {
        match self.role {
            Role::Route => Ok(self.reference),
            Role::Receipt { .. } => Err(Error::Denied),
        }
    }
}

impl RouteRef {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan_resident(plan);
    }

    pub(crate) fn identify(
        self,
        held: &mut TurnAccess<'_>,
        receipt: Grant,
        current: ExecutionBindingId,
        required: u8,
        inspect: bool,
    ) -> Result<RouteId, Error> {
        let Role::Receipt { rights, audience } = receipt.role else {
            return Err(Error::Denied);
        };
        if receipt.reference != self || audience != current || rights.0 & required != required {
            return Err(Error::Denied);
        }
        let route = self.storage.resident_at(held, self.origin)?;
        if route.origin != current || inspect && !route.open {
            return Err(Error::Denied);
        }
        if inspect && !route.supports_inspect() {
            return Err(Error::Unsupported);
        }
        Ok(route.id)
    }
}

/// An original provider supplies one route and its independent return custody.
pub struct RouteSlot(ObjectSlot<Route>);

impl RouteSlot {
    pub const fn new() -> Self {
        Self(ObjectSlot::new())
    }
}

impl Default for RouteSlot {
    fn default() -> Self {
        Self::new()
    }
}

pub struct RouteAccess {
    id: RouteId,
    publication: Published<Route>,
    reference: RouteRef,
    pub route_revoker: BranchRevoker,
    pub receipt_revoker: BranchRevoker,
}

impl RouteAccess {
    pub fn id(&self) -> RouteId {
        self.id
    }

    pub fn revoke(&self, mode: TurnMode) -> Result<(), Error> {
        Ok(self.publication.revoke(mode)?)
    }

    pub fn advance(&self, mode: TurnMode) -> Result<cage::ObjectProgress, Error> {
        Ok(self.publication.advance(mode)?)
    }

    pub fn discover_root(
        &self,
        records: &'static PendPool<Grant>,
        cursor: &mut pend::RecordCursor,
        budget: usize,
    ) -> Result<pend::RecordDiscovery<Grant>, Error> {
        Ok(self.publication.discover_root(records, cursor, budget)?)
    }

    /// Called only after the exact route has detached; a parked original
    /// Call continues to own its reserved record after authority revocation.
    pub fn retire(&self, mode: TurnMode) -> Result<(), Error> {
        let (returned, material) = self
            .reference
            .storage
            .take_returned_if(self.reference.origin, |route| !route.owes_work())?;
        drop(material);
        Ok(returned.retire(mode)?)
    }

    /// Stop new admissible use without revoking the independent receipt.
    pub fn shut(&self, mode: TurnMode) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        self.publication.plan_custody(&mut plan);
        plan.acquire(mode, |held| {
            self.publication
                .update_resident(held, |route| route.open = false)?;
            Ok(())
        })?
    }
}

pub(in crate::basis) struct FoundingSeal(());

/// The actual target's two installed positions and the provider's original
/// publish/return custody. Preparation consumes neither a root nor an ordinal.
pub(crate) struct PreparedRoute<'a> {
    issuer: &'a CageOwner,
    position: &'static ObjectSlot<Route>,
    records: &'static PendPool<Grant>,
    pair: [InitialDelivery; 2],
    rights: ReceiptRights,
    observer: Option<(InitialDelivery, ExecutionBindingId, ReceiptRights)>,
}

impl<'a> PreparedRoute<'a> {
    pub(crate) fn new(
        issuer: &'a CageOwner,
        position: &'static RouteSlot,
        records: &'static PendPool<Grant>,
        receiver: &CageOwner,
        consent: InitialReceive,
        rights: ReceiptRights,
    ) -> Result<Self, Error> {
        let route = receiver.initial_delivery(consent, 0)?;
        if route.count() != 2 {
            return Err(cage::Error::TypeMismatch.into());
        }
        Ok(Self {
            issuer,
            position: &position.0,
            records,
            pair: [route, receiver.initial_delivery(consent, 1)?],
            rights,
            observer: None,
        })
    }

    pub(crate) fn with_observer(
        mut self,
        receiver: &CageOwner,
        consent: InitialReceive,
        audience: ExecutionBindingId,
        rights: ReceiptRights,
    ) -> Result<Self, Error> {
        let delivery = receiver.initial_delivery(consent, 0)?;
        if delivery.count() != 1 {
            return Err(cage::Error::TypeMismatch.into());
        }
        self.observer = Some((delivery, audience, rights));
        Ok(self)
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.position
            .plan_publication(self.issuer.directory(), plan);
        self.records.plan_publication(plan);
        self.pair[0].plan(plan);
        if let Some((observer, _, _)) = self.observer {
            observer.plan(plan);
        }
    }

    pub(crate) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        provider: &Provision,
        binding: ExecutionBindingId,
        contract: Contract,
        inspect: bool,
    ) -> Result<(RouteAccess, Option<BranchRevoker>), Error> {
        let [route, receipt] = self.pair;
        let roots = 2 + usize::from(self.observer.is_some());
        let (publication, (id, route_revoker, receipt_revoker, observer_revoker)) =
            self.position.publish_group(
                self.issuer.directory(),
                held,
                roots,
                |held, _| {
                    route.check(held)?;
                    receipt.check(held)?;
                    if let Some((observer, _, _)) = self.observer {
                        observer.check(held)?;
                    }
                    self.records.check_publications(held, roots)?;
                    let last = held.access(&provider.ordinal).ok_or(Error::Protection)?;
                    let ordinal = last.checked_add(1).ok_or(Error::IdentityExhausted)?;
                    Ok::<_, Error>(RouteId {
                        provider: provider.namespace,
                        ordinal: NonZeroU64::new(ordinal).expect("nonzero route ordinal"),
                    })
                },
                |held, group, origin, id| {
                    let reference = RouteRef {
                        storage: self.position,
                        origin,
                    };
                    let (_, route_revoker) = route.issue_root(
                        held,
                        self.records,
                        Grant {
                            reference,
                            role: Role::Route,
                        },
                        group,
                    );
                    let (_, receipt_revoker) = receipt.issue_root(
                        held,
                        self.records,
                        Grant {
                            reference,
                            role: Role::Receipt {
                                rights: self.rights,
                                audience: binding,
                            },
                        },
                        group,
                    );
                    let observer_revoker = self.observer.map(|(observer, audience, rights)| {
                        let (_, revoker) = observer.issue_root(
                            held,
                            self.records,
                            Grant {
                                reference,
                                role: Role::Receipt { rights, audience },
                            },
                            group,
                        );
                        observer.publish_receipt(held, group);
                        revoker
                    });
                    receipt.publish_receipt(held, group);
                    *held.access(&provider.ordinal).expect("original provider") = id.ordinal.get();
                    (
                        Route {
                            id,
                            origin: binding,
                            open: true,
                            contract,
                            inspect,
                            requests: request::Slot::EMPTY,
                        },
                        (id, route_revoker, receipt_revoker, observer_revoker),
                    )
                },
                FoundingSeal(()),
            )?;
        let reference = RouteRef {
            storage: self.position,
            origin: publication.origin(),
        };
        Ok((
            RouteAccess {
                id,
                reference,
                publication,
                route_revoker,
                receipt_revoker,
            },
            observer_revoker,
        ))
    }
}
