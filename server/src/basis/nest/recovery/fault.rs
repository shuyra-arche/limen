//! Qualify an actual fault against this processor's native tree and the live
//! address owner. A present leaf, a closing view or insufficient rights denies recovery.
use super::*;
use crate::{
    basis::{
        nest::{ContextId, ContextRef, CpuContextSlot, mapping::Editor},
        room::Occupancy,
    },
    metal::{
        processor::treaty::{PageFaultCause, PageFaultReport},
        sync::treaty::{TurnAccess, TurnPlan},
    },
};
use limen_treaty::model::InternalAddress;

/// A descriptor names an original request. The Pager uses its own Nest and
/// Flat holdings to act on it. No page-table or kernel object pointer is encoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FaultNotice {
    pub attempt: RecoveryAttempt,
    pub target: RecoveryAddress,
    pub occupancy: Occupancy,
    pub pc: InternalAddress,
    pub cause: PageFaultCause,
    pub deadline: u64,
}

impl FaultNotice {
    /// Fixed little-endian CPU fault description. The sequence resolves to the
    /// retained typed identities at the receiving queue. Reserved bytes are zero.
    pub(crate) fn descriptor(&self, serial: u64) -> [u8; 40] {
        let mut bytes = [0; 40];
        bytes[0] = 1;
        bytes[1] = self.cause as u8;
        bytes[8..16].copy_from_slice(&serial.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.pc.get().to_le_bytes());
        bytes[24..32].copy_from_slice(&self.target.address.get().to_le_bytes());
        bytes[32..].copy_from_slice(&self.deadline.to_le_bytes());
        bytes
    }
}

pub(crate) struct FaultTarget {
    pub terms: RecoveryAddress,
    binding: ContextRef,
    route: route::FaultRoute,
}
impl NestWorker<'_, '_> {
    pub(crate) fn fault_target(
        &mut self,
        report: PageFaultReport,
        mode: TurnMode,
    ) -> Result<FaultTarget, Error> {
        self.projection_editor().fault_target(report, mode)
    }
}
impl CpuContextSlot {
    pub(crate) fn fault_target(
        &self,
        context: ContextId,
        report: PageFaultReport,
        mode: TurnMode,
    ) -> Result<FaultTarget, Error> {
        self.with_editor(context, |editor| editor.fault_target(report, mode))
    }
}
impl Editor<'_, '_, '_> {
    fn fault_target(&self, report: PageFaultReport, mode: TurnMode) -> Result<FaultTarget, Error> {
        use crate::metal::memory::mmu::internal::riscv64::context::Context;
        let (_, native) = self.root.installed().ok_or(Error::Shut)?;
        if !native.is_current()
            || native.processor() != report.processor.get()
            || native.root().is_none()
            || Context::current()
                .is_none_or(|r| r.bits() != report.satp || r.root() != native.root())
        {
            return Err(Error::Scope);
        }
        let address = report.address.into();
        let binding = self.binding;
        let (span, extent) = binding.state().acquire(|state| {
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
            Ok::<_, Error>((
                source.id,
                RecoveryExtent::resolve(span.range, address, source.source)?,
            ))
        })??;
        if !self
            .root
            .admits_span(super::super::cpu_range(extent.range), mode)
            .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        let terms = RecoveryAddress {
            context: binding.context(),
            span,
            address,
            access: match report.cause {
                PageFaultCause::Load => Rights::READ,
                PageFaultCause::Store => Rights::WRITE,
                PageFaultCause::Instruction => Rights::EXECUTE,
            },
        };
        binding.state().acquire(|state| {
            let (source, current) = state.checked_recovery_extent(terms)?;
            if current != extent {
                return Err(Error::Busy);
            }
            let route = source.route.ok_or(Error::Shut)?;
            state.check_fault_position(terms, current.range)?;
            Ok(FaultTarget {
                binding,
                terms,
                route,
            })
        })?
    }
}
impl FaultTarget {
    pub(crate) fn nest(&self) -> &'static Nest {
        self.binding.nest
    }
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.route.queue.0)
            .map_err(|_| Error::Capacity)?;
        self.route.grant.plan_admission(plan).map_err(Error::Pend)
    }
    pub(crate) fn validate(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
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
    route: route::FaultRoute,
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
        plan.insert(&self.route.queue.0)
            .map_err(|_| Error::Capacity)?;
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
