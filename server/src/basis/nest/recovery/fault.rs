//! Discover and recheck the original logical fault and its selected route.
use super::{delivery, request};
use crate::basis::correspondence::MappedPage;
use limen_treaty::model::{NestAddress, NestRange};
use {
    crate::{
        basis::{
            cell::Rights,
            nest::{
                DeckLocator, DeckPermit, Error, FaultNotice, NestStorage, Qualification,
                RecoveryAddress, SpanId,
            },
            pend::HoldingAccess,
            room::Occupancy,
        },
        utils::sync::treaty::{TurnAccess, TurnPlan},
    },
    metal::{
        memory::mmu::treaty::Privilege, model::InternalAddress, processor::treaty::PageFaultCause,
    },
};

pub(crate) struct FaultTarget {
    terms: RecoveryAddress,
    binding: DeckLocator,
    route: delivery::route::FaultRoute,
    privilege: Privilege,
    qualification: &'static crate::basis::nest::Qualification,
}
pub(crate) struct FaultCandidate {
    binding: DeckLocator,
    terms: RecoveryAddress,
    extent: MappedPage,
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
                    deck: self.deck(),
                    span: id,
                    address,
                    access,
                },
                extent: source
                    .source
                    .coordinates()
                    .locate(span.range, address)
                    .ok_or(Error::Scope)?,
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
            if source.privilege(self.terms.deck)? != privilege {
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
    pub(crate) fn span(&self) -> SpanId {
        self.terms.span
    }

    pub(crate) fn prepare(
        &self,
        permit: HoldingAccess<DeckPermit>,
    ) -> Result<FaultAdmission<'_>, Error> {
        let request = self.binding.owner().prepare_request(self.terms, permit)?;
        Ok(FaultAdmission {
            target: self,
            request,
        })
    }

    fn validate(&self, held: &mut TurnAccess<'_>) -> Result<delivery::Vacancy, Error> {
        self.qualification.check_open(held)?;
        self.binding.check_continuation(held)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let (source, extent) = state.checked_recovery_extent(self.terms)?;
        if source.privilege(self.terms.deck)? != self.privilege {
            return Err(Error::Scope);
        }
        let current = source.route.ok_or(Error::Shut)?;
        if self.route.grant != current.grant {
            return Err(Error::Shut);
        }
        state.check_fault_position(self.terms, extent.range)?;
        current.check(held)
    }
}

/// The route and request belong to the same resolved fault. Check queue
/// capacity before creating a request that must be delivered in this Turn.
pub(crate) struct FaultAdmission<'a> {
    target: &'a FaultTarget,
    request: request::RequestAdmission<'a>,
}

impl<'a> FaultAdmission<'a> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'a, '_>) -> Result<(), Error> {
        self.request.plan(plan)?;
        self.target.qualification.plan(plan)?;
        self.target.route.plan(plan)
    }

    pub(crate) fn publish(
        &self,
        held: &mut TurnAccess<'_>,
        occupancy: Occupancy,
        pc: InternalAddress,
        cause: PageFaultCause,
        deadline: u64,
    ) -> Result<FaultNotice, Error> {
        let vacancy = self.target.validate(held)?;
        let request = self.request.commit(held)?;
        request.delivered = true;
        let notice = FaultNotice {
            attempt: request.attempt,
            target: request.terms,
            occupancy,
            pc,
            cause,
            deadline,
        };
        vacancy.publish(held, notice);
        Ok(notice)
    }
}

pub(crate) struct FaultRetry<'a> {
    retry: request::Retry<'a>,
    route: delivery::route::FaultRoute,
    notice: &'a FaultNotice,
}

impl NestStorage {
    pub(crate) fn prepare_fault_retry<'a>(
        &'a self,
        notice: &'a FaultNotice,
    ) -> Result<FaultRetry<'a>, Error> {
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
            notice,
        })
    }
}

impl<'a> FaultRetry<'a> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'a, '_>) -> Result<(), Error> {
        self.retry.plan(plan)?;
        self.route.plan(plan)
    }

    pub(crate) fn publish(&self, held: &mut TurnAccess<'_>) -> Result<FaultNotice, Error> {
        let route = held
            .access(&self.retry.nest.state)
            .expect("Nest")
            .check_recovery_address(self.notice.target)?
            .route
            .ok_or(Error::Shut)?;
        if route.grant != self.route.grant {
            return Err(Error::Shut);
        }
        let vacancy = route.check(held)?;
        let attempt = self.retry.commit(held)?;
        let next = FaultNotice {
            attempt,
            ..*self.notice
        };
        vacancy.publish(held, next);
        Ok(next)
    }
}
