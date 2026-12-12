//! Publish a trusted page-fault description after the exact native departure.
mod ending;
mod error;
mod parked;
mod qualification;
use crate::cross::custody::internal::{Binding, Custody, DeckSlot};
pub use ending::end_page_fault;
pub use parked::Parked;

use crate::cross::continuation::{Current, UnitPool, check_dispatchers, with_unit_room};
use core::ops::Range;
pub use error::Error;
use metal::processor::treaty;
use {
    crate::{
        basis::{
            flat::BoundSource,
            nest::{
                DeckId, DeckPermit, FaultNotice, RecoveryAttempt, recovery::fault::FaultTarget,
            },
            pend::{self, HoldingAccess},
            room::{LeaveDestination, Occupancy, Room},
            sign::Sign,
            unit::fault::{FaultSlot, FaultStep, FaultWait},
        },
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{DispatchSet, PageFaultReport},
    },
};

impl Current {
    /// Pay for the original fault and fix its absolute deadline before executing
    /// the instruction. The dispatcher discovers the slot from this Unit.
    pub fn bind_fault_source<const N: usize>(
        &self,
        slot: &'static FaultSlot,
        span: crate::basis::nest::SpanId,
        permit: HoldingAccess<DeckPermit>,
        sign: &'static Sign<'static, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        if !metal::processor::treaty::page_fault_supported() {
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
            .acquire(|units| units.live(self.id())?.0.memory.native().ok_or(Error::State))??;
        let mut space = TurnWorkspace::<6>::new();
        let mut plan = space.plan();
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.room.state).expect("Room");
        slot.plan(&mut plan).expect("continuation");
        native.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| {
            held.access(&self.room.state)
                .expect("Room")
                .check_occupied(occupancy)?;
            native.check_execution(held)?;
            let binding = held
                .access(&self.units.state)
                .expect("Unit")
                .live_binding(self.id())?;
            if binding.memory.context() != Some(native.context())
                || binding.memory.native().map(|origin| origin.original.id)
                    != Some(native.original.id)
                || binding.fault().is_some()
            {
                return Err(Error::State);
            }
            self.units.bind_fault(
                held,
                self.id(),
                slot,
                span,
                permit,
                deadline,
                sign.identity(),
            )?;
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
    context: DeckId,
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
            let slot = binding.fault().ok_or(match report.origin {
                treaty::PageFaultOrigin::User => Error::Unsupported,
                treaty::PageFaultOrigin::Supervisor => Error::State,
            })?;
            Ok::<_, Error>((
                binding.memory.reference().ok_or(Error::State)?.context(),
                binding.memory.native().ok_or(Error::State)?,
                slot,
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
        owner: &DeckSlot,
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
        owner: &DeckSlot,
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
                ending::end_rejected(self, sign, error)?;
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
        self.slot.plan(&mut plan).expect("fault");
        plan.acquire(TurnMode::Slow, |held| {
            let (binding, _) = held
                .access(&self.units.state)
                .expect("Unit")
                .live(self.occupancy.unit())?;
            if !binding.fault().is_some_and(|f| core::ptr::eq(f, self.slot))
                || binding.memory.native().map(|native| native.original.id)
                    != Some(self.native.original.id)
            {
                return Err(Error::Gone);
            }
            let state = self.slot.observe(held, self.occupancy.unit())?;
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
            self.slot.arm(
                held,
                FaultWait {
                    notice,
                    registration,
                    report: self.report,
                },
            );
            local.settle(receipt);
            Ok(())
        })?
    }
    fn original(&self) -> Result<Option<RecoveryAttempt>, Error> {
        if self.dispatchers.pending_page_fault(self.occupancy)? != Some(self.report) {
            return Err(Error::Gone);
        }
        let state = self.slot.snapshot(self.occupancy.unit())?;
        match state.step.notice() {
            Some(n) if n.occupancy != self.occupancy => Err(Error::Gone),
            n => Ok(n.map(|n| n.attempt)),
        }
    }
    fn deliver<const N: usize>(
        &self,
        target: FaultTarget,
        sign: &Sign<'_, N, Occupancy>,
        mode: TurnMode,
    ) -> Result<RecoveryAttempt, Error> {
        let continuation = self.slot.snapshot(self.occupancy.unit())?;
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
        self.slot.plan(&mut plan).expect("original fault");
        request.plan(&mut plan)?;
        target.plan(&mut plan)?;
        self.native.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let slot = self.slot.observe(held, self.occupancy.unit())?;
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
                || !binding.fault().is_some_and(|p| core::ptr::eq(p, self.slot))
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
            self.slot.submitted(held, notice);
            Ok(attempt)
        })?
    }
}

/// An original fault was not ready to retire; all outstanding ownership
/// remains at its original request and Unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetirementError {
    State,
    Busy,
    Acquire(crate::utils::sync::treaty::TurnAcquireError),
    Unit(crate::basis::unit::Error),
    Nest(crate::basis::nest::Error),
}

impl From<crate::utils::sync::treaty::TurnAcquireError> for RetirementError {
    fn from(error: crate::utils::sync::treaty::TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<crate::basis::unit::Error> for RetirementError {
    fn from(error: crate::basis::unit::Error) -> Self {
        Self::Unit(error)
    }
}

impl From<crate::basis::nest::Error> for RetirementError {
    fn from(error: crate::basis::nest::Error) -> Self {
        Self::Nest(error)
    }
}

pub(in crate::cross) fn settle_ending(
    units: &UnitPool,
    room: &Room,
    unit: crate::basis::unit::UnitId,
) -> Result<(), RetirementError> {
    let source = units.state.acquire(|u| {
        let Some(b) = u.binding(unit)? else {
            return Ok::<_, RetirementError>(None);
        };
        let Some(slot) = b.fault() else {
            return Ok(None);
        };
        let memory = b
            .memory
            .reference()
            .ok_or(RetirementError::State)?
            .binding();
        u.ending_binding(unit)?;
        Ok(Some((slot, memory)))
    })??;
    let Some((slot, memory)) = source else {
        return Ok(());
    };
    if room.state.acquire(|r| r.admitted(unit))? {
        return Err(RetirementError::Busy);
    }
    if let Some(request) = slot.request_for(unit)? {
        memory.owner().cancel_original_request(request.request)?;
    }
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    plan.insert(&units.state).expect("original Unit");
    slot.plan(&mut plan).expect("original fault");
    plan.acquire(TurnMode::Slow, |held| {
        units
            .retire_fault(held, unit, slot)
            .map_err(RetirementError::from)
    })?
}

impl Current {
    /// Admit synchronous page-fault capture for a live, paged Kernel Unit.
    /// Its original Occupancy remains accountable until the dispatcher handles
    /// the exact captured fault and settles the native Leave receipt.
    ///
    /// # Safety
    /// Every instruction in the range must permit suspension with the Unit's
    /// complete integer state and stable stack, or terminal departure if the
    /// fault is denied. No live lock, outstanding cleanup or borrowed machine
    /// control may cross that boundary. Keep the native Hook resident.
    pub unsafe fn allow_page_fault_in(&mut self, span: Range<usize>) -> Result<Occupancy, Error> {
        if !treaty::page_fault_supported() || self.is_funded() || self.has_segment() {
            return Err(Error::Unsupported);
        }
        let running = self.running()?;
        if !running.has_native_root() {
            return Err(Error::Unsupported);
        }
        running.check_wait()?;
        let continuation = with_unit_room(self.units, self.room, |units, room| {
            room.check_occupied(running.occupancy)?;
            let (binding, continuation) = units.live(self.id())?;
            if binding.memory.reference().is_none()
                || binding.extension.is_some()
                || binding.affinity.paired()
            {
                return Err(Error::Unsupported);
            }
            Ok(continuation)
        })?;
        running
            .local
            .allow_page_fault_in(span, continuation)
            .then_some(running.occupancy)
            .ok_or(Error::State)
    }
}
