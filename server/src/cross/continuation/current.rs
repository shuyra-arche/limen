//! Stable Unit continuation with freshly observed processor occupancy.

use core::marker::PhantomData;
use {
    crate::basis::{
        room::{FundId, LeaveDestination, Occupancy, Room},
        sign::SignId,
        unit::{self, FundedWaitReply, UnitId, Units},
    },
    metal::processor::treaty::{self, DispatchIdentity, Dispatcher, LocalExecution, Terminal},
};

use super::{Error, KernelBinding, UnitPool, local, with_unit_room};

#[derive(Clone, Copy)]
pub(in crate::cross) struct FundEntry {
    pub(in crate::cross) id: FundId,
    pub(in crate::cross) sign: SignId,
    pub(in crate::cross) closes: u64,
    pub(in crate::cross) wait_reply: &'static FundedWaitReply,
}

/// The currently running trusted Unit, scoped to its entry and continuation.
pub struct Current {
    pub(crate) units: &'static UnitPool,
    pub(crate) room: &'static Room,
    dispatchers: &'static [Dispatcher<Occupancy>],
    unit: UnitId,
    local: PhantomData<*mut ()>,
    stoppable: bool,
    pub(super) funded: Option<FundEntry>,
    pub(super) segment_terminal: Option<Terminal>,
}

/// One observed local occupancy on the original dispatcher. An ordinary
/// continuation acquires it again on each use, including after Yield.
pub(crate) struct Running<'current> {
    pub(in crate::cross) local: LocalExecution<'static, Occupancy>,
    current: PhantomData<&'current Current>,
    pub(crate) occupancy: Occupancy,
    pub(in crate::cross) native: Option<metal::memory::mmu::treaty::Context>,
}

/// The exact occupancy to which one User step may return. Capturing this
/// position grants no access by itself, and it cannot be reused on Yield.
#[must_use]
pub struct UserStep {
    #[cfg(limen_target)]
    pub(super) initial: Option<&'static dyn super::FirstEnter>,
    occupancy: Occupancy,
    native: metal::memory::mmu::treaty::Context,
    local: PhantomData<*mut ()>,
}

impl Running<'_> {
    pub(crate) fn check_leave(&self) -> Result<(), Error> {
        if !treaty::cooperative_ready_in(self.native) {
            return Err(Error::Unsupported);
        }
        if !treaty::can_switch() {
            return Err(Error::Protection);
        }
        Ok(())
    }

    pub(in crate::cross) fn check_wait(&self) -> Result<(), Error> {
        if !treaty::cooperative_ready_in(self.native) || !treaty::can_switch() {
            return Err(Error::Protection);
        }
        Ok(())
    }

    pub(in crate::cross) fn has_native_root(&self) -> bool {
        self.native.is_some_and(|native| native.root().is_some())
    }
}

impl Current {
    #[cfg(limen_target)]
    pub(in crate::cross) fn entered(
        units: &'static UnitPool,
        room: &'static Room,
        dispatchers: &'static [Dispatcher<Occupancy>],
        unit: UnitId,
        stoppable: bool,
        funded: Option<FundEntry>,
        segment_terminal: Option<Terminal>,
    ) -> Self {
        Self {
            units,
            room,
            dispatchers,
            unit,
            local: PhantomData,
            stoppable,
            funded,
            segment_terminal,
        }
    }

    pub(in crate::cross) fn is_funded(&self) -> bool {
        self.funded.is_some()
    }

    pub(crate) fn running(&self) -> Result<Running<'_>, Error> {
        self.room.check_scope(self.unit.scope())?;
        if self.room.dispatchers != DispatchIdentity::of(self.dispatchers) {
            return Err(Error::Protection);
        }
        let (processor, local) = local(self.dispatchers)?;
        if local.on_dispatcher_stack() {
            return Err(Error::Protection);
        }
        let (occupancy, native) = local
            .running_context()
            .filter(|(active, _)| {
                active.unit() == self.unit && active.processor() == processor.get()
            })
            .ok_or(Error::Gone)?;
        Ok(Running {
            local,
            occupancy,
            native,
            current: PhantomData,
        })
    }

    /// Observe the occupancy before entering or capturing native User state.
    pub fn user_step(&self) -> Result<UserStep, Error> {
        let running = self.running()?;
        if self.is_funded() || self.has_segment() {
            return Err(Error::Unsupported);
        }
        let native = running
            .native
            .filter(|root| root.root().is_some())
            .ok_or(Error::Unsupported)?;
        Ok(UserStep {
            #[cfg(limen_target)]
            initial: None,
            occupancy: running.occupancy,
            native,
            local: PhantomData,
        })
    }

    #[cfg(limen_target)]
    pub(in crate::cross) fn user_context(
        &self,
    ) -> Result<metal::memory::mmu::treaty::Context, Error> {
        Ok(self.user_step()?.native)
    }

    #[cfg(limen_target)]
    pub(crate) fn check_first_step(
        &self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        step: &UserStep,
    ) -> Result<(), Error> {
        let (units, room) = held
            .access_pair(&self.units.state, &self.room.state)
            .ok_or(Error::Protection)?;
        room.check_continuing(step.occupancy)?;
        units.live(self.unit)?;
        Ok(())
    }

    /// Revalidate the original local dispatch before returning to User. The
    /// original occupancy still owns any native work accepted before a Stop;
    /// the authorization Turn ends before the instruction boundary.
    pub fn enter_user_step<R>(
        &self,
        step: UserStep,
        enter: impl FnOnce() -> R,
    ) -> Result<R, Error> {
        let running = self.running()?;
        if running.occupancy != step.occupancy || running.native != Some(step.native) {
            return Err(Error::Gone);
        }
        running.check_leave()?;
        with_unit_room(self.units, self.room, |units, room| {
            room.check_continuing(step.occupancy)?;
            units.live(self.unit)?;
            if !running.local.on_stack(units.stack_range(self.unit)?) {
                return Err(Error::Protection);
            }
            Ok(())
        })?;
        #[cfg(limen_target)]
        if let Some(service) = step.initial {
            service.authorize(self, &step)?;
        }
        Ok(enter())
    }

    pub(in crate::cross) fn has_segment(&self) -> bool {
        self.segment_terminal.is_some()
    }

    pub(in crate::cross) fn has_multiple_dispatchers(&self) -> bool {
        self.dispatchers.len() > 1
    }

    pub(in crate::cross) fn fund_entry(&self) -> Option<FundEntry> {
        self.funded
    }

    pub fn id(&self) -> UnitId {
        self.unit
    }

    pub(in crate::cross) fn source_unit(&self) -> (&'static UnitPool, UnitId) {
        (self.units, self.unit)
    }

    pub(in crate::cross) fn has_current_source(&self) -> bool {
        self.running().is_ok()
    }

    /// Observe the exact current dispatch, not the previous suspended one.
    pub fn occupancy(&self) -> Result<Occupancy, Error> {
        Ok(self.running()?.occupancy)
    }

    /// The hardware identity of the processor executing this continuation.
    pub fn processor(&self) -> usize {
        self.occupancy().expect("original running Unit").processor()
    }

    pub(in crate::cross) fn admit_resumed(&self) -> Result<(), Error> {
        if self.stoppable {
            self.resume_with(|_| Ok(()))?;
        }
        Ok(())
    }

    /// A real transfer has put this continuation back on a processor.
    /// Consume any saved result under the same decision which admits its
    /// return to Kernel code. STOP may have won between Occupy and the switch.
    pub(in crate::cross) fn resume_with<R>(
        &self,
        consume: impl FnOnce(&mut Units<KernelBinding>) -> Result<R, unit::Error>,
    ) -> Result<R, Error> {
        // An ordinary observation result belongs to the newly running
        // Occupancy even when this entry has no external Stop cutpoint.
        let running = self.running()?;
        let occupancy = running.occupancy;
        let decision = with_unit_room(self.units, self.room, |units, room| {
            room.check_occupied(occupancy)?;
            if !running.local.on_stack(units.stack_range(self.unit)?) {
                return Err(Error::Protection);
            }
            if let Some(stack) = units.stopping_stack(self.unit)? {
                room.request_leave(occupancy, LeaveDestination::Release)?;
                return Ok(Err(stack));
            }
            units.live(self.unit)?;
            Ok(Ok(consume(units)?))
        })?;
        match decision {
            Ok(result) => Ok(result),
            Err(stack) => {
                // Only this new occupancy can issue its machine leave. The
                // original dispatcher will settle its receipt and release it.
                unsafe { running.local.leave(occupancy, stack) };
                unreachable!("terminal Kernel continuation resumed")
            }
        }
    }
}

impl Running<'_> {
    /// Join the original Unit continuation and Room park in the caller's Turn.
    /// The caller has reserved the matching Route position before this commit.
    pub(crate) fn park_call(
        &self,
        current: &Current,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
    ) -> Result<&'static treaty::Continuation, Error> {
        let call = self.occupancy;
        let (units, room) = held
            .access_pair(&current.units.state, &current.room.state)
            .ok_or(Error::Protection)?;
        if call.unit() != current.id() || !self.local.on_stack(units.stack_range(call.unit())?) {
            return Err(Error::Protection);
        }
        let (_, context) = units.live(call.unit())?;
        let park = units.call_park(call)?;
        room.park_call(call)?;
        park.publish();
        Ok(context)
    }

    /// # Safety
    /// The caller has jointly published this park and its reserved return,
    /// released the Turn and retained this exact local stack.
    pub(crate) unsafe fn leave_call(
        self,
        current: &Current,
        context: &'static treaty::Continuation,
    ) -> Result<unit::CallResult, Error> {
        unsafe { self.local.leave(self.occupancy, context) };
        current.resume_with(|units| units.take_call(self.occupancy))
    }
}
