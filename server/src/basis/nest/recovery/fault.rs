//! Discover and recheck the original logical fault and its selected route.
use super::{delivery, request};
use limen_treaty::model::{NestAddress, NestRange};
use {
    crate::{
        basis::{
            cell::Rights,
            nest::{
                DeckId, DeckPermit, Error, NestStorage, Qualification, RecoveryAddress,
                RecoveryAttempt, SpanId,
            },
            pend::HoldingAccess,
            room::Occupancy,
        },
        utils::{
            identity::treaty::Key,
            sync::treaty::{TurnAccess, TurnPlan},
        },
    },
    metal::{
        memory::mmu::treaty::Privilege, model::InternalAddress, processor::treaty::PageFaultCause,
    },
};

pub(crate) fn access(cause: PageFaultCause) -> Rights {
    match cause {
        PageFaultCause::Load => Rights::READ,
        PageFaultCause::Store => Rights::WRITE,
        PageFaultCause::Instruction => Rights::EXECUTE,
    }
}

/// A notice may outlive the request and its Nest. Keep the original Nest
/// once, in the attempt, and both exact positions. Reading these values
/// never consults a live directory or confers authority on the Pager.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FaultNotice {
    attempt: RecoveryAttempt,
    deck: Key<()>,
    span: Key<()>,
    address: NestAddress,
    pub occupancy: Occupancy,
    pub pc: InternalAddress,
    pub cause: PageFaultCause,
    pub deadline: u64,
}

impl FaultNotice {
    pub fn attempt(&self) -> RecoveryAttempt {
        self.attempt
    }

    pub fn target(&self) -> RecoveryAddress {
        let nest = self.attempt.nest();
        RecoveryAddress {
            deck: DeckId::at(nest, self.deck),
            span: SpanId(self.span.in_scope(nest)),
            address: self.address,
            access: access(self.cause),
        }
    }
}

pub(crate) struct FaultTarget {
    terms: RecoveryAddress,
    route: delivery::route::FaultRoute,
    qualification: &'static crate::basis::nest::Qualification,
}

impl DeckId {
    /// Release the original Nest before the native owner checks the range.
    /// A Span cannot replace its source or audience. Withdrawal leaves it
    /// permanently closed to recovery. Recheck that exact relationship,
    /// including the address and the report's privilege, after the callback.
    pub(crate) fn fault_target(
        self,
        address: NestAddress,
        access: Rights,
        qualification: &'static Qualification,
        privilege: Privilege,
        check_range: impl FnOnce(NestRange) -> Result<(), Error>,
    ) -> Result<FaultTarget, Error> {
        let (span, range) = self.state().acquire(|state| {
            let id = state.span_at(self.nest(), address).ok_or(Error::Scope)?;
            let source = state.recovery_for(id).map_err(|_| Error::Scope)?;
            let span = state.span_observation(id)?;
            let page = source
                .source
                .coordinates()
                .locate(span.range, address)
                .ok_or(Error::Scope)?;
            Ok::<_, Error>((id, page.range))
        })??;
        check_range(range)?;
        let terms = RecoveryAddress {
            deck: self,
            span,
            address,
            access,
        };
        self.state().acquire(|state| {
            let (source, current, allowed) = state.checked_recovery_extent(terms)?;
            if current.range != range {
                return Err(Error::Busy);
            }
            if allowed != privilege {
                return Err(Error::Scope);
            }
            let route = source.fault_route().ok_or(Error::Shut)?;
            state.check_fault_position(terms, current.range)?;
            Ok(FaultTarget {
                terms,
                route,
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
        let request = self
            .terms
            .deck
            .owner()
            .prepare_request(&self.terms, permit)?;
        Ok(FaultAdmission {
            target: self,
            request,
        })
    }

    fn validated_route(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<delivery::route::FaultRoute, Error> {
        self.qualification.check_open(held)?;
        self.terms.deck.check_continuation(held)?;
        let state = held.access(self.terms.deck.state()).expect("original Nest");
        // The exact Deck and Span still have to pass the live audience
        // check. They cannot acquire a different privilege in place.
        let (source, extent, _) = state.checked_recovery_extent(self.terms)?;
        let current = source.fault_route().ok_or(Error::Shut)?;
        if self.route.grant != current.grant {
            return Err(Error::Shut);
        }
        state.check_fault_position(self.terms, extent.range)?;
        Ok(current)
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
        let terms = self.target.terms;
        if terms.access != access(cause) {
            return Err(Error::Scope);
        }
        self.target.validated_route(held)?.deliver(held, |held| {
            Ok(FaultNotice {
                attempt: self.request.commit(held, true)?,
                deck: terms.deck.directory_position(),
                span: terms.span.0.local(),
                address: terms.address,
                occupancy,
                pc,
                cause,
                deadline,
            })
        })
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
        let retry = self.prepare_retry(&notice.attempt, Some(notice.target()))?;
        let route = self.state.acquire(|s| {
            s.check_recovery_address(notice.target())?
                .fault_route()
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
            .access(&self.notice.attempt.nest().storage().state)
            .expect("Nest")
            .check_recovery_address(self.notice.target())?
            .fault_route()
            .ok_or(Error::Shut)?;
        if route.grant != self.route.grant {
            return Err(Error::Shut);
        }
        route.deliver(held, |held| {
            Ok(FaultNotice {
                attempt: self.retry.commit(held, true)?,
                ..*self.notice
            })
        })
    }
}
