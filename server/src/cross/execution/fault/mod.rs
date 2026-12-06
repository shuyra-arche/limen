//! Publish a trusted page-fault description after the exact native departure.
mod end;
mod parked;
mod qualification;
use crate::cross::mapping::internal::{Binding, ContextSlot, Custody};
pub use end::end_page_fault;
pub use parked::Parked;

use super::{Current, Error, UnitPool, check_dispatchers};
use crate::{
    basis::{
        flat::BoundSource,
        nest::FaultNotice,
        nest::{ContextId, ContextPermit, RecoveryAttempt, recovery::fault::FaultTarget},
        pend::{self, HoldingAccess},
        room::{LeaveDestination, Occupancy, Room},
        sign::Sign,
        unit::fault::{FaultContinuation, FaultSlot, FaultStep, FaultWait},
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{DispatchSet, PageFaultReport},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

impl Current {
    /// Pay for the original fault and fix its absolute deadline before executing
    /// the instruction. The dispatcher discovers the slot from this Unit.
    pub fn bind_fault_source<const N: usize>(
        &self,
        slot: &'static FaultSlot,
        span: crate::basis::nest::SpanId,
        permit: HoldingAccess<ContextPermit>,
        sign: &'static Sign<'static, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        if !crate::metal::processor::treaty::page_fault_supported() {
            return Err(Error::Unsupported);
        }
        let occupancy = self.occupancy()?;
        let deadline = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
        if sign.clock.processor() != occupancy.processor()
            || deadline == u64::MAX
            || sign.clock.sample().ok_or(Error::Timing)?.count() >= deadline
        {
            return Err(Error::Timing);
        }
        let native = self
            .units
            .state
            .acquire(|units| units.live(self.unit)?.0.memory.native().ok_or(Error::State))??;
        let mut space = TurnWorkspace::<6>::new();
        let mut plan = space.plan();
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.room.state).expect("Room");
        plan.insert(&slot.0).expect("continuation");
        native.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| {
            held.access(&self.room.state)
                .expect("Room")
                .check_occupied(occupancy)?;
            native.check_execution(held)?;
            let binding = held
                .access(&self.units.state)
                .expect("Unit")
                .live_binding_mut(self.unit)?;
            if binding.memory.context() != Some(native.context())
                || binding.memory.native().map(|origin| origin.original.id)
                    != Some(native.original.id)
                || binding.fault.is_some()
            {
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
                sign: sign.identity(),
                step: FaultStep::Bound,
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
    native: Binding,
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
        let (context, native, slot) = units.state.acquire(|u| {
            let (binding, _) = u.live(occupancy.unit())?;
            Ok::<_, Error>((
                binding.memory.reference().ok_or(Error::State)?.context(),
                binding.memory.native().ok_or(Error::State)?,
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
            native,
            report,
        })
    }
    /// Submit using the address owner's own installed CPU tree.
    pub fn deliver_local<const N: usize>(
        &self,
        owner: &mut Custody<'_, '_>,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        if owner.context() != self.context {
            return Err(Error::Gone);
        }
        if let Some(old) = self.original()? {
            return Ok(old);
        }
        let target = owner.with_fault_usage(|binding, root| {
            qualification::target(
                binding,
                self.native.qualification(),
                root,
                self.report,
                mode,
            )
        })?;
        self.deliver(target, sign, mode)
    }
    /// Submit from the independently installed additional CPU Context.
    pub fn deliver_peer<const N: usize>(
        &self,
        owner: &ContextSlot,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        if let Some(old) = self.original()? {
            return Ok(old);
        }
        let target = owner.with_fault_usage(self.context, |binding, root| {
            qualification::target(
                binding,
                self.native.qualification(),
                root,
                self.report,
                mode,
            )
        })?;
        self.deliver(target, sign, mode)
    }
    /// Make the last local delivery attempt. A full or closed receiver and a
    /// revoked delivery grant can end an unpublished fault in this profile.
    /// A successful delivery retains its ordinary request and recovery path.
    pub fn deliver_local_or_end<const N: usize>(
        &self,
        owner: &mut Custody<'_, '_>,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<Option<RecoveryAttempt>, Error> {
        self.finish_delivery(self.deliver_local(owner, sign, mode), sign)
    }

    /// Make the last delivery attempt on the original peer CPU Context.
    pub fn deliver_peer_or_end<const N: usize>(
        &self,
        owner: &ContextSlot,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<Option<RecoveryAttempt>, Error> {
        self.finish_delivery(self.deliver_peer(owner, sign, mode), sign)
    }

    fn finish_delivery<const N: usize>(
        &self,
        result: Result<RecoveryAttempt, Error>,
        sign: &Sign<'_, N, Occupancy>,
    ) -> Result<Option<RecoveryAttempt>, Error> {
        use crate::basis::nest::{Error as NestError, delivery::Error as DeliveryError};

        match result {
            Ok(attempt) => Ok(Some(attempt)),
            Err(
                error @ (Error::Timing
                | Error::Nest(
                    NestError::Delivery(
                        DeliveryError::Capacity | DeliveryError::Shut | DeliveryError::Exhausted,
                    )
                    | NestError::Pend(pend::Error::Revoked),
                )),
            ) => {
                end::end_rejected(self, sign, error)?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Transfer the captured departure into the ordinary Room wait. The
    /// continuation remains with the Unit and the dispatcher becomes available.
    pub fn arm<const N: usize>(&self, sign: &Sign<'_, N, Occupancy>) -> Result<(), Error> {
        let (_, local) = self.dispatchers.resident_dispatcher()?;
        let receipt = local
            .stopped()
            .filter(|r| r.occupancy() == self.occupancy && r.page_fault() == Some(self.report))
            .ok_or(Error::Gone)?;
        let mut space = TurnWorkspace::<4>::new();
        let mut plan = space.plan();
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.room.state).expect("Room");
        plan.insert(&sign.deadlines).expect("Sign");
        plan.insert(&self.slot.0).expect("fault");
        plan.acquire(TurnMode::Slow, |held| {
            let (binding, _) = held
                .access(&self.units.state)
                .expect("Unit")
                .live(self.occupancy.unit())?;
            if !binding.fault.is_some_and(|f| core::ptr::eq(f, self.slot))
                || binding.memory.native().map(|native| native.original.id)
                    != Some(self.native.original.id)
            {
                return Err(Error::Gone);
            }
            let state = held
                .access(&self.slot.0)
                .expect("fault")
                .as_ref()
                .copied()
                .ok_or(Error::Gone)?;
            if state.sign != sign.identity()
                || sign.clock.sample().ok_or(Error::Timing)?.count() >= state.deadline
            {
                return Err(Error::Timing);
            }
            let FaultStep::Submitted(notice) = state.step else {
                return Err(Error::State);
            };
            if notice.occupancy != self.occupancy || state.unit != self.occupancy.unit() {
                return Err(Error::Gone);
            }
            let (room, deadlines) = held
                .access_pair(&self.room.state, &sign.deadlines)
                .expect("Room and Sign");
            room.check_unfunded(self.occupancy)?;
            let registration = deadlines
                .arm(self.occupancy, state.deadline)
                .map_err(|_| Error::Capacity)?;
            if let Err(e) = room.request_leave(self.occupancy, LeaveDestination::Wait(registration))
            {
                deadlines
                    .unarm(registration, self.occupancy)
                    .expect("just armed");
                return Err(e.into());
            }
            room.vacate(receipt).expect("original fault receipt");
            held.access(&self.slot.0)
                .expect("fault")
                .as_mut()
                .expect("original Unit")
                .step = FaultStep::Armed(FaultWait {
                notice,
                registration,
                report: self.report,
            });
            local.settle(receipt);
            Ok(())
        })?
    }
    fn original(&self) -> Result<Option<RecoveryAttempt>, Error> {
        if self.dispatchers.pending_page_fault(self.occupancy)? != Some(self.report) {
            return Err(Error::Gone);
        }
        self.slot.0.acquire(|s| {
            let state = s
                .filter(|s| s.unit == self.occupancy.unit())
                .ok_or(Error::Gone)?;
            match state.step.notice() {
                Some(n) if n.occupancy != self.occupancy => Err(Error::Gone),
                n => Ok(n.map(|n| n.attempt)),
            }
        })?
    }
    fn deliver<const N: usize>(
        &self,
        target: FaultTarget,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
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
        let mut space = TurnWorkspace::<
            { 6 + BoundSource::TURNS + pend::HOLDING_TURNS + 2 * pend::CHAIN_TURNS },
        >::new();
        let mut pins = [const { None }; BoundSource::PINS + 3 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.units.state).expect("original Unit");
        plan.insert(&self.room.state).expect("original Room");
        plan.insert(&self.slot.0).expect("original fault");
        request.plan(&mut plan)?;
        target.plan(&mut plan)?;
        self.native.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let slot = held
                .access(&self.slot.0)
                .expect("original fault")
                .filter(|s| s.unit == self.occupancy.unit())
                .ok_or(Error::Gone)?;
            if let Some(n) = slot.step.notice() {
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
            if binding.memory.context() != Some(self.context)
                || binding.memory.native().map(|native| native.original.id)
                    != Some(self.native.original.id)
                || !binding.fault.is_some_and(|p| core::ptr::eq(p, self.slot))
            {
                return Err(Error::Gone);
            }
            held.access(&self.room.state)
                .expect("Room")
                .check_occupied(self.occupancy)?;
            if slot.sign != sign.identity()
                || sign.clock.sample().ok_or(Error::Timing)?.count() >= slot.deadline
            {
                return Err(Error::Timing);
            }
            self.native.check_execution(held)?;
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
                .step = FaultStep::Submitted(notice);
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
        let memory = b.memory.reference().ok_or(Error::State)?.binding();
        u.ending_binding_mut(unit)?;
        Ok(Some((slot, memory)))
    })??;
    let Some((slot, memory)) = source else {
        return Ok(());
    };
    if room.state.acquire(|r| r.admitted(unit))? {
        return Err(Error::Busy);
    }
    if let Some(request) = slot.request_for(unit)? {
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
