//! Publish a trusted page-fault description after the exact native departure.
use super::{Current, Error, UnitPool, check_dispatchers};
use crate::{
    basis::{
        copy::FaultNotice,
        nest::{ContextId, ContextPermit, CpuContextSlot, FaultTarget, LocalNest, RecoveryAttempt},
        pend::{self, HoldingAccess},
        room::{Occupancy, Room},
        unit::fault::{FaultContinuation, FaultSlot},
    },
    metal::{
        processor::treaty::{DispatchSet, PageFaultReport},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

impl Current {
    /// Pay for the original fault and fix its absolute deadline before executing
    /// the instruction. The dispatcher discovers the slot from this Unit.
    pub fn bind_fault_source(
        &self,
        slot: &'static FaultSlot,
        span: crate::basis::nest::SpanId,
        permit: HoldingAccess<ContextPermit>,
        deadline: u64,
    ) -> Result<(), Error> {
        let occupancy = self.occupancy()?;
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.room.state).expect("Room");
        plan.insert(&slot.0).expect("continuation");
        plan.acquire(TurnMode::Slow, |held| {
            held.access(&self.room.state)
                .expect("Room")
                .check_occupied(occupancy)?;
            let binding = held
                .access(&self.units.state)
                .expect("Unit")
                .live_binding_mut(self.unit)?;
            if binding.memory.is_none() || binding.fault.is_some() {
                return Err(Error::State);
            }
            if held.access(&slot.0).expect("continuation").is_some() {
                return Err(Error::Capacity);
            }
            held.access(&self.units.state)
                .expect("Unit")
                .live_binding_mut(self.unit)?
                .fault = Some(slot);
            *held.access(&slot.0).expect("continuation") = Some(FaultContinuation {
                unit: self.unit,
                span,
                permit,
                deadline,
                notice: None,
            });
            Ok(())
        })?
    }
}

/// Trusted dispatcher access to the exact stopped occupancy and its retained
/// metadata. A caller-supplied address or report cannot construct this origin.
pub struct Stopped<'a> {
    units: &'a UnitPool,
    room: &'a Room,
    dispatchers: &'a DispatchSet<Occupancy>,
    occupancy: Occupancy,
    slot: &'static FaultSlot,
    context: ContextId,
    report: PageFaultReport,
}
impl<'a> Stopped<'a> {
    pub fn discover(
        units: &'a UnitPool,
        room: &'a Room,
        dispatchers: &'a DispatchSet<Occupancy>,
        occupancy: Occupancy,
    ) -> Result<Self, Error> {
        check_dispatchers(room, dispatchers)?;
        room.check_scope(units.scope)?;
        let report = dispatchers
            .pending_page_fault(occupancy)?
            .ok_or(Error::Gone)?;
        let (context, slot) = units.state.acquire(|u| {
            let (binding, _) = u.live(occupancy.unit())?;
            Ok::<_, Error>((
                binding.memory.as_ref().ok_or(Error::State)?.context(),
                binding.fault.ok_or(Error::State)?,
            ))
        })??;
        Ok(Self {
            units,
            room,
            dispatchers,
            occupancy,
            slot,
            context,
            report,
        })
    }
    /// Submit using the address owner's own installed CPU tree.
    pub fn deliver_local(
        &self,
        owner: &mut LocalNest<'_, '_>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        if owner.context() != self.context {
            return Err(Error::Gone);
        }
        if let Some(old) = self.original()? {
            return Ok(old);
        }
        self.deliver(owner.fault_target(self.report, mode)?, mode)
    }
    /// Submit from the independently installed additional CPU Context.
    pub fn deliver_peer(
        &self,
        owner: &CpuContextSlot,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        if let Some(old) = self.original()? {
            return Ok(old);
        }
        self.deliver(owner.fault_target(self.context, self.report, mode)?, mode)
    }
    fn original(&self) -> Result<Option<RecoveryAttempt>, Error> {
        if self.dispatchers.pending_page_fault(self.occupancy)? != Some(self.report) {
            return Err(Error::Gone);
        }
        self.slot.0.acquire(|s| {
            let state = s
                .filter(|s| s.unit == self.occupancy.unit())
                .ok_or(Error::Gone)?;
            match state.notice {
                Some(n) if n.occupancy != self.occupancy => Err(Error::Gone),
                n => Ok(n.map(|n| n.attempt)),
            }
        })?
    }
    fn deliver(&self, target: FaultTarget, mode: TurnMode) -> Result<RecoveryAttempt, Error> {
        let continuation = self.slot.0.acquire(|s| {
            s.filter(|r| r.unit == self.occupancy.unit())
                .ok_or(Error::Gone)
        })??;
        if target.terms.span != continuation.span {
            return Err(Error::Gone);
        }
        let request = target
            .nest()
            .prepare_request(target.terms, continuation.permit)?;
        let mut space = TurnWorkspace::<{ 8 + pend::HOLDING_TURNS + 2 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(&self.units.state).expect("original Unit");
        plan.insert(&self.room.state).expect("original Room");
        plan.insert(&self.slot.0).expect("original fault");
        request.plan(&mut plan)?;
        target.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let slot = held
                .access(&self.slot.0)
                .expect("original fault")
                .filter(|s| s.unit == self.occupancy.unit())
                .ok_or(Error::Gone)?;
            if let Some(n) = slot.notice {
                return if n.occupancy == self.occupancy {
                    Ok(n.attempt)
                } else {
                    Err(Error::Gone)
                };
            }
            let (binding, _) = held
                .access(&self.units.state)
                .expect("Unit")
                .live(self.occupancy.unit())?;
            if binding.memory.as_ref().map(|m| m.context()) != Some(self.context)
                || !binding.fault.is_some_and(|p| core::ptr::eq(p, self.slot))
            {
                return Err(Error::Gone);
            }
            held.access(&self.room.state)
                .expect("Room")
                .check_occupied(self.occupancy)?;
            target.validate(held)?;
            let attempt = request.commit(held)?;
            let notice = FaultNotice {
                attempt,
                target: target.terms,
                occupancy: self.occupancy,
                pc: self.report.pc,
                cause: self.report.cause,
                deadline: slot.deadline,
            };
            target.publish(held, notice);
            held.access(&self.slot.0)
                .expect("original fault")
                .as_mut()
                .expect("prepaid slot")
                .notice = Some(notice);
            Ok(attempt)
        })?
    }
}

pub(super) fn settle_ending(
    units: &UnitPool,
    room: &Room,
    unit: crate::basis::unit::UnitId,
) -> Result<(), Error> {
    let source = units.state.acquire(|u| {
        let Some(b) = u.binding(unit)? else {
            return Ok::<_, Error>(None);
        };
        let Some(slot) = b.fault else {
            return Ok(None);
        };
        let memory = b.memory.as_ref().ok_or(Error::State)?.binding();
        u.ending_binding_mut(unit)?;
        Ok(Some((slot, memory)))
    })??;
    let Some((slot, memory)) = source else {
        return Ok(());
    };
    if room.state.acquire(|r| r.admitted(unit))? {
        return Err(Error::Busy);
    }
    if let Some(request) = slot.request()? {
        memory.owner().cancel_original_request(request.request)?;
    }
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    plan.insert(&units.state).expect("original Unit");
    plan.insert(&slot.0).expect("original fault");
    plan.acquire(TurnMode::Slow, |held| {
        let b = held
            .access(&units.state)
            .expect("Unit")
            .ending_binding_mut(unit)?;
        if b.fault.is_none() {
            return Ok(());
        }
        if !b.fault.is_some_and(|p| core::ptr::eq(slot, p)) {
            return Err(Error::Gone);
        }
        b.fault = None;
        let state = held.access(&slot.0).expect("continuation");
        assert!(state.is_some_and(|r| r.unit == unit));
        *state = None;
        Ok(())
    })?
}
