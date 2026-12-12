//! Discover and recheck the original logical fault and its selected route.
use super::{RecoveryExtent, delivery, request};
use limen_treaty::model::{NestAddress, NestRange};
use {
    crate::{
        basis::{
            cell::Rights,
            nest::{DeckLocator, Error, FaultNotice, Nest, Qualification, RecoveryAddress},
        },
        utils::sync::treaty::{TurnAccess, TurnPlan},
    },
    metal::memory::mmu::treaty::Privilege,
};

pub(crate) struct FaultTarget {
    pub terms: RecoveryAddress,
    binding: DeckLocator,
    route: delivery::route::FaultRoute,
    privilege: Privilege,
    qualification: &'static crate::basis::nest::Qualification,
}
pub(crate) struct FaultCandidate {
    binding: DeckLocator,
    terms: RecoveryAddress,
    extent: RecoveryExtent,
}

impl DeckLocator {
    pub(crate) fn locate_fault(
        self,
        address: NestAddress,
        access: Rights,
    ) -> Result<FaultCandidate, Error> {
        self.state().acquire(|state| {
            let id = state
                .address
                .spans
                .containing(address)
                .ok_or(Error::Scope)?;
            let source = state.recovery_for(id).map_err(|_| Error::Scope)?;
            let span = state.address.spans.observe(id)?;
            Ok(FaultCandidate {
                binding: self,
                terms: RecoveryAddress {
                    context: self.context(),
                    span: source.id,
                    address,
                    access,
                },
                extent: RecoveryExtent::resolve(span.range, address, source.source)?,
            })
        })?
    }
}

impl FaultCandidate {
    pub(crate) fn range(&self) -> NestRange {
        self.extent.range
    }

    pub(crate) fn resolve_route(
        self,
        qualification: &'static Qualification,
        privilege: Privilege,
    ) -> Result<FaultTarget, Error> {
        self.binding.state().acquire(|state| {
            let (source, current) = state.checked_recovery_extent(self.terms)?;
            if current != self.extent {
                return Err(Error::Busy);
            }
            if source.privilege(self.terms.context)? != privilege {
                return Err(Error::Scope);
            }
            let route = source.route.ok_or(Error::Shut)?;
            state.check_fault_position(self.terms, current.range)?;
            Ok(FaultTarget {
                binding: self.binding,
                terms: self.terms,
                route,
                privilege,
                qualification,
            })
        })?
    }
}

impl FaultTarget {
    pub(crate) fn nest(&self) -> &'static Nest {
        self.binding.nest.slot
    }
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        self.route.queue.plan(plan)?;
        self.route.grant.plan_admission(plan).map_err(Error::Pend)
    }
    pub(crate) fn validate(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.qualification.check_open(held)?;
        self.binding.check_continuation(held)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let (source, extent) = state.checked_recovery_extent(self.terms)?;
        if source.privilege(self.terms.context)? != self.privilege {
            return Err(Error::Scope);
        }
        let current = source.route.ok_or(Error::Shut)?;
        if self.route.grant != current.grant {
            return Err(Error::Shut);
        }
        state.check_fault_position(self.terms, extent.range)?;
        current.check(held)
    }
    pub(crate) fn publish(&self, held: &mut TurnAccess<'_>, notice: FaultNotice) {
        held.access(self.binding.state())
            .expect("Nest")
            .request(notice.attempt)
            .expect("accepted original request")
            .delivered = true;
        self.route.queue.publish(held, notice);
    }
}

pub(crate) struct FaultRetry<'a> {
    retry: request::Retry<'a>,
    route: delivery::route::FaultRoute,
    nest: &'a Nest,
}
impl Nest {
    pub(crate) fn prepare_fault_retry(&self, notice: FaultNotice) -> Result<FaultRetry<'_>, Error> {
        let retry = self.prepare_retry(notice.attempt)?;
        if !retry.original.delivered || retry.original.terms != notice.target {
            return Err(Error::Scope);
        }
        let route = self.state.acquire(|s| {
            s.check_recovery_address(notice.target)?
                .route
                .ok_or(Error::Shut)
        })??;
        Ok(FaultRetry {
            retry,
            route,
            nest: self,
        })
    }
}
impl<'a> FaultRetry<'a> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'a, '_>) -> Result<(), Error> {
        self.retry.plan(plan)?;
        self.route.queue.plan(plan)?;
        self.route.grant.plan_admission(plan).map_err(Error::Pend)
    }
    pub(crate) fn publish(
        &self,
        held: &mut TurnAccess<'_>,
        previous: FaultNotice,
    ) -> Result<FaultNotice, Error> {
        let route = held
            .access(&self.nest.state)
            .expect("Nest")
            .check_recovery_address(previous.target)?
            .route
            .ok_or(Error::Shut)?;
        if route.grant != self.route.grant {
            return Err(Error::Shut);
        }
        route.check(held)?;
        let attempt = self.retry.commit(held, true)?;
        let next = FaultNotice {
            attempt,
            ..previous
        };
        route.queue.publish(held, next);
        Ok(next)
    }
}
