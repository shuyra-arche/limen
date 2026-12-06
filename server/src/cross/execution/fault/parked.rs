//! Progress the original fault while its Unit is off the processor.
use super::{
    DispatchSet, Error, FaultSlot, FaultStep, FaultWait, Occupancy, RecoveryAttempt, Room, Sign,
    TurnMode, TurnWorkspace, UnitPool, check_dispatchers, pend,
};

use crate::basis::{
    flat::BoundSource,
    nest::projection::PROJECTION_TURNS,
    unit::{End, ExecutionFault, FaultReason},
};

#[derive(Clone, Copy)]
enum Decision {
    Stop,
    SourceShut,
    Expire,
}

/// A parked fault remains independently discoverable after the dispatcher
/// consumes its original Leave. Reusing a Unit slot cannot recover an old wait.
pub struct Parked<'a> {
    units: &'a UnitPool,
    room: &'a Room,
    slot: &'static FaultSlot,
    wait: FaultWait,
}
impl<'a> Parked<'a> {
    pub fn discover(
        units: &'a UnitPool,
        room: &'a Room,
        unit: crate::basis::unit::UnitId,
    ) -> Result<Self, Error> {
        room.check_scope(units.scope)?;
        let slot = units
            .state
            .acquire(|u| u.live(unit).map(|(b, _)| b.fault))??
            .ok_or(Error::Gone)?;
        let state = slot
            .0
            .acquire(|s| s.filter(|s| s.unit == unit))?
            .ok_or(Error::Gone)?;
        let wait = state.step.parked().ok_or(Error::Gone)?;
        Ok(Self {
            units,
            room,
            slot,
            wait,
        })
    }

    fn binding(&self) -> Result<crate::cross::mapping::internal::Binding, Error> {
        let original = self.wait.notice.occupancy.unit();
        self.units.state.acquire(|u| {
            let (b, _) = u.live(original)?;
            b.memory
                .reference()
                .filter(|m| m.context() == self.wait.notice.target.context)
                .and(b.memory.native())
                .filter(|native| native.context() == self.wait.notice.target.context)
                .ok_or(Error::Gone)
        })?
    }

    fn check_wait<'held, const N: usize>(
        &self,
        held: &'held mut crate::metal::sync::treaty::TurnAccess<'_>,
        sign: &Sign<'_, N, Occupancy>,
    ) -> Result<&'held FaultStep, Error> {
        let state = held
            .access(&self.slot.0)
            .expect("fault")
            .as_ref()
            .ok_or(Error::Gone)?;
        if state.step.parked() != Some(self.wait) {
            return Err(Error::Gone);
        }
        if state.sign != sign.identity()
            || sign.clock.sample().ok_or(Error::Timing)?.count() >= state.deadline
        {
            return Err(Error::Timing);
        }
        Ok(&state.step)
    }

    /// The original Unit and source jointly replace one still unaccepted
    /// attempt and enqueue its exact successor for an independent handler.
    pub fn redeliver<const N: usize>(
        &self,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        let binding = self.binding()?;
        let retry = binding
            .logical
            .owner()
            .prepare_fault_retry(self.wait.notice)?;
        let mut space =
            TurnWorkspace::<{ 7 + BoundSource::TURNS + 3 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; BoundSource::PINS + 3 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        retry.plan(&mut plan)?;
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.slot.0).expect("fault");
        binding.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            if !matches!(self.check_wait(held, sign)?, FaultStep::Armed(_)) {
                return Err(Error::State);
            }
            binding.check_continuation(held)?;
            let (b, _) = held
                .access(&self.units.state)
                .expect("Unit")
                .live(self.wait.notice.occupancy.unit())?;
            if !b.fault.is_some_and(|s| core::ptr::eq(s, self.slot))
                || b.memory.native().map(|origin| origin.original.id) != Some(binding.original.id)
            {
                return Err(Error::Gone);
            }
            let next = retry.publish(held, self.wait.notice)?;
            held.access(&self.slot.0)
                .expect("fault")
                .as_mut()
                .expect("live Unit")
                .step = FaultStep::Armed(FaultWait {
                notice: next,
                ..self.wait
            });
            Ok(next.attempt)
        })?
    }

    /// Accept a recovery notification into the ordinary Ready queue only while
    /// the original published view can still supply this access.
    pub fn wake<const N: usize>(&self, sign: &Sign<'_, N, Occupancy>) -> Result<bool, Error> {
        let original = self.wait.notice.occupancy;
        let binding = self.binding()?;
        let result = binding
            .logical
            .owner()
            .with_recovery_ready::<{ 7 + PROJECTION_TURNS + pend::CHAIN_TURNS }, _>(
                self.wait.notice.attempt,
                TurnMode::Slow,
                |plan| {
                    plan.insert(&self.slot.0).expect("fault");
                    plan.insert(&self.units.state).expect("Unit");
                    plan.insert(&self.room.state).expect("Room");
                    plan.insert(&sign.deadlines).expect("Sign");
                    binding.plan(plan).expect("prepaid original source");
                },
                |held| {
                    self.check_wait(held, sign)?;
                    binding.check_continuation(held)?;
                    let (b, _) = held
                        .access(&self.units.state)
                        .expect("Unit")
                        .live(original.unit())?;
                    if !b.fault.is_some_and(|f| core::ptr::eq(f, self.slot))
                        || b.memory.native().map(|origin| origin.original.id)
                            != Some(binding.original.id)
                    {
                        return Err(Error::Gone);
                    }
                    let (room, deadlines) = held
                        .access_pair(&self.room.state, &sign.deadlines)
                        .expect("Room and Sign");
                    if !room.ready_after(original) {
                        room.settle_timeout(original, self.wait.registration)?;
                        deadlines
                            .withdraw(self.wait.registration, original)
                            .expect("exact waiting registration");
                    }
                    held.access(&self.slot.0)
                        .expect("original fault")
                        .as_mut()
                        .expect("parked Unit")
                        .step = FaultStep::Checking(self.wait);
                    Ok::<_, Error>(())
                },
            )?;
        Ok(result.transpose()?.is_some())
    }

    fn wait_again<const N: usize>(&self, sign: &Sign<'_, N, Occupancy>) -> Result<(), Error> {
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(&self.room.state).expect("Room");
        plan.insert(&sign.deadlines).expect("Sign");
        plan.insert(&self.slot.0).expect("fault");
        plan.acquire(TurnMode::Slow, |held| {
            self.check_wait(held, sign)?;
            let original = self.wait.notice.occupancy;
            let (room, deadlines) = held
                .access_pair(&self.room.state, &sign.deadlines)
                .expect("Room and Sign");
            if room.ready_after(original) {
                let next = deadlines
                    .arm(original, self.wait.notice.deadline)
                    .map_err(|_| Error::Capacity)?;
                if let Err(e) = room.rearm_after(original, next) {
                    deadlines.unarm(next, original).expect("just armed");
                    return Err(e.into());
                }
                held.access(&self.slot.0)
                    .expect("fault")
                    .as_mut()
                    .expect("original Unit")
                    .step = FaultStep::Armed(FaultWait {
                    registration: next,
                    ..self.wait
                });
            }
            Ok(())
        })?
    }

    /// Recheck the same Ready view at actual Room entry, on the original
    /// processor, and resume the retained machine frame at its original PC.
    pub fn resume<const N: usize>(
        &self,
        dispatchers: &DispatchSet<Occupancy>,
        sign: &Sign<'_, N, Occupancy>,
    ) -> Result<Option<Occupancy>, Error> {
        check_dispatchers(self.room, dispatchers)?;
        let (id, local) = dispatchers.resident_dispatcher()?;
        let original = self.wait.notice.occupancy;
        if id != self.wait.report.processor {
            return Err(Error::Gone);
        }
        let binding = self.binding()?;
        let native = binding.native()?;
        let result = binding
            .logical
            .owner()
            .with_recovery_ready::<{ 5 + PROJECTION_TURNS + pend::CHAIN_TURNS }, _>(
                self.wait.notice.attempt,
                TurnMode::Slow,
                |plan| {
                    plan.insert(&self.slot.0).expect("fault");
                    plan.insert(&self.units.state).expect("Unit");
                    plan.insert(&self.room.state).expect("Room");
                    binding.plan(plan).expect("prepaid original source");
                },
                |held| {
                    if !matches!(self.check_wait(held, sign)?, FaultStep::Checking(_)) {
                        return Err(Error::Busy);
                    }
                    if binding.check_execution(held)? != native {
                        return Err(Error::Busy);
                    }
                    let (units, room) = held
                        .access_pair(&self.units.state, &self.room.state)
                        .expect("Unit and Room");
                    if !room.ready_after(original) || room.candidate(id)? != Some(original.unit()) {
                        return Err(Error::Busy);
                    }
                    let (b, frame) = units.live(original.unit())?;
                    if !b.fault.is_some_and(|f| core::ptr::eq(f, self.slot))
                        || b.memory.native().map(|origin| origin.original.id)
                            != Some(binding.original.id)
                        || b.affinity != Some(id)
                        || b.memory
                            .reference()
                            .is_none_or(|m| m.context() != binding.context())
                        || !unsafe { local.permits_fault_resume(frame, self.wait.report, native) }
                    {
                        return Err(Error::Protection);
                    }
                    let occupancy = room.occupy_recoverable(id, original.unit())?;
                    held.access(&self.slot.0)
                        .expect("fault")
                        .as_mut()
                        .expect("original Unit")
                        .step = FaultStep::Restoring {
                        wait: self.wait,
                        occupancy,
                    };
                    Ok::<_, Error>((occupancy, frame))
                },
            )?;
        let Some((occupancy, frame)) = result.transpose()? else {
            self.wait_again(sign)?;
            return Ok(None);
        };
        unsafe { local.resume_page_fault(occupancy, frame, self.wait.report, native) };
        // The native dispatcher has returned on its own stack. This API always
        // consumes the saved frame; the original Stopped receipt persists until
        // the caller vacates. Reserving Room's occupancy alone proves neither.
        let receipt = local
            .stopped()
            .expect("restored fault made an actual departure");
        assert!(receipt.occupancy() == occupancy && !receipt.unused());
        self.slot
            .0
            .acquire(|slot| {
                let original = slot.as_mut().expect("original fault retained across entry");
                assert!(
                    matches!(original.step, FaultStep::Restoring { wait, occupancy: entered }
                if wait == self.wait && entered == receipt.occupancy())
                );
                original.step = FaultStep::Entered(self.wait.notice);
            })
            .expect("original resident dispatcher Turn");
        Ok(Some(occupancy))
    }

    /// Cancel the original suspended fault. An accepted publication is retained
    /// by its Nest while the Unit proceeds through ordinary Ending.
    pub fn cancel<const N: usize>(&self, sign: &Sign<'_, N, Occupancy>) -> Result<(), Error> {
        self.end(sign, Decision::Stop)
    }

    /// The exact original Span has permanently closed or been retired.
    pub fn end_source_shut<const N: usize>(
        &self,
        sign: &Sign<'_, N, Occupancy>,
    ) -> Result<(), Error> {
        self.end(sign, Decision::SourceShut)
    }

    /// The original clock must have reached the original absolute deadline.
    pub fn expire<const N: usize>(&self, sign: &Sign<'_, N, Occupancy>) -> Result<(), Error> {
        self.end(sign, Decision::Expire)
    }

    fn end<const N: usize>(
        &self,
        sign: &Sign<'_, N, Occupancy>,
        decision: Decision,
    ) -> Result<(), Error> {
        let original = self.wait.notice.occupancy;
        let binding = self.binding()?;
        let mut space = TurnWorkspace::<5>::new();
        let mut plan = space.plan();
        plan.insert(binding.logical.state()).expect("original Nest");
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.room.state).expect("Room");
        plan.insert(&sign.deadlines).expect("Sign");
        plan.insert(&self.slot.0).expect("fault");
        plan.acquire(TurnMode::Slow, |held| {
            let (b, _) = held
                .access(&self.units.state)
                .expect("Unit")
                .live(original.unit())?;
            if !b.fault.is_some_and(|f| core::ptr::eq(f, self.slot)) {
                return Err(Error::Gone);
            }
            let state = held
                .access(&self.slot.0)
                .expect("fault")
                .as_ref()
                .ok_or(Error::Gone)?;
            if state.step.parked() != Some(self.wait) {
                return Err(Error::Gone);
            }
            if state.sign != sign.identity() {
                return Err(Error::Timing);
            }
            let deadline = state.deadline;
            let armed = matches!(state.step, FaultStep::Armed(_));
            let ready = held
                .access(&self.room.state)
                .expect("Room")
                .ready_after(original);
            // Only deadline settlement can make an Armed admission Ready. A
            // source wake installs Checking under the same Room protection.
            let end = if armed && ready {
                End::Faulted(ExecutionFault::kernel_page(FaultReason::TimedOut))
            } else {
                match decision {
                    Decision::Stop => End::Cancelled,
                    Decision::SourceShut => {
                        if !super::end::source_shut(
                            held,
                            binding.logical,
                            self.wait.notice.target.span,
                        )? {
                            return Err(Error::Busy);
                        }
                        End::Faulted(ExecutionFault::kernel_page(FaultReason::SourceShut))
                    }
                    Decision::Expire => {
                        if sign.clock.sample().ok_or(Error::Timing)?.count() < deadline {
                            return Err(Error::Timing);
                        }
                        End::Faulted(ExecutionFault::kernel_page(FaultReason::TimedOut))
                    }
                }
            };
            let (room, deadlines) = held
                .access_pair(&self.room.state, &sign.deadlines)
                .expect("Room and Sign");
            // The ordinary expiry service may already have moved this exact
            // admission to Ready and recycled the index under this same pair.
            if !ready {
                room.settle_timeout(original, self.wait.registration)?;
                deadlines
                    .withdraw(self.wait.registration, original)
                    .expect("exact waiting registration");
            }
            room.cancel_ready(original.unit())
                .expect("settled original admission");
            binding
                .logical
                .owner()
                .close_fault_attempt(self.wait.notice.attempt.request, held);
            held.access(&self.units.state)
                .expect("Unit")
                .begin_end(original.unit(), end)
                .expect("original live Unit");
            Ok(())
        })?
    }
}
