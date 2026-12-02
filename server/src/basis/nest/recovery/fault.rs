//! Discover and recheck the original logical fault and its selected route.
use super::*;
use crate::{
    basis::{
        cell::table::CellPage,
        nest::{ContextId, ContextRef, CpuContextSlot},
    },
    metal::{
        memory::mmu::internal::Usage,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};

pub(crate) struct FaultTarget {
    pub terms: RecoveryAddress,
    binding: ContextRef,
    route: delivery::route::FaultRoute,
    qualification: &'static crate::basis::nest::Qualification,
}
impl CpuWorker<'_, '_> {
    pub(crate) fn with_fault_usage(
        &self,
        qualify: impl FnOnce(ContextRef, &Usage<'_, '_, CellPage>) -> Result<FaultTarget, Error>,
    ) -> Result<FaultTarget, Error> {
        qualify(self.binding(), &self.native.payload.root)
    }
}

impl CpuContextSlot {
    pub(crate) fn with_fault_usage(
        &self,
        context: ContextId,
        qualify: impl FnOnce(ContextRef, &Usage<'_, '_, CellPage>) -> Result<FaultTarget, Error>,
    ) -> Result<FaultTarget, Error> {
        self.with_editor(context, |editor| qualify(editor.binding, editor.root))
    }
}

pub(crate) struct FaultCandidate {
    binding: ContextRef,
    terms: RecoveryAddress,
    extent: RecoveryExtent,
}

impl ContextRef {
    pub(crate) fn locate_fault(
        self,
        address: NestAddress,
        access: Rights,
    ) -> Result<FaultCandidate, Error> {
        self.state().acquire(|state| {
            let (source, span) = state
                .recovery
                .iter()
                .flatten()
                .find_map(|source| {
                    state
                        .spans
                        .observe(source.id)
                        .ok()
                        .filter(|span| span.range.contains(address))
                        .map(|span| (source, span))
                })
                .ok_or(Error::Scope)?;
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

    pub(crate) fn resolve_route(self) -> Result<FaultTarget, Error> {
        self.binding.state().acquire(|state| {
            let (source, current) = state.checked_recovery_extent(self.terms)?;
            if current != self.extent {
                return Err(Error::Busy);
            }
            let route = source.route.ok_or(Error::Shut)?;
            state.check_fault_position(self.terms, current.range)?;
            Ok(FaultTarget {
                binding: self.binding,
                terms: self.terms,
                route,
                qualification: state.cpu_qualification(self.binding.context())?,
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
        self.binding.check_current(held)?;
        let state = held.access(self.binding.state()).expect("original Nest");
        let (source, extent) = state.checked_recovery_extent(self.terms)?;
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
        let attempt = self.retry.commit(held)?;
        let next = FaultNotice {
            attempt,
            ..previous
        };
        route.queue.publish(held, next);
        Ok(next)
    }
}
