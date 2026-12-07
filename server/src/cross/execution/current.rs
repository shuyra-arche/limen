//! Stable Unit continuation with freshly observed processor occupancy.

use crate::{
    basis::{
        cage::{CageBinding, CageLocator},
        room::{LeaveDestination, Occupancy, Room},
        sign::Sign,
        unit::{self, End, UnitId, Units},
    },
    metal::{
        chrono::treaty::Deadline,
        processor::treaty::{self, DispatchIdentity, Dispatcher, LocalExecution, Terminal},
    },
};
use core::{marker::PhantomData, ops::Range};

#[cfg(limen_target)]
use super::fund;
use super::{
    Entry, Error, KernelBinding, UnitPool, fund::FundEntry, local, wait::wait_until, with_unit_room,
};
use crate::cross::cage::CageSource;

/// The currently running trusted Unit, scoped to its entry and continuation.
pub struct Current {
    native: Option<crate::metal::memory::mmu::treaty::Context>,
    pub(super) units: &'static UnitPool,
    pub(super) room: &'static Room,
    pub(super) dispatchers: &'static [Dispatcher<Occupancy>],
    pub(super) unit: UnitId,
    local: PhantomData<*mut ()>,
    stoppable: bool,
    pub(super) funded: Option<FundEntry>,
    pub(super) segment_terminal: Option<Terminal>,
}

/// One observed local occupancy on the original dispatcher. An ordinary
/// continuation acquires it again on each use, including after Yield.
pub(super) struct Running<'current> {
    pub(super) local: LocalExecution<'static, Occupancy>,
    current: PhantomData<&'current Current>,
    pub(super) occupancy: Occupancy,
}

impl Current {
    pub(super) fn running(&self) -> Result<Running<'_>, Error> {
        self.room.check_scope(self.unit.scope())?;
        if self.room.dispatchers != DispatchIdentity::of(self.dispatchers) {
            return Err(Error::Protection);
        }
        let (processor, local) = local(self.dispatchers)?;
        if local.on_dispatcher_stack() {
            return Err(Error::Protection);
        }
        let occupancy = local
            .running()
            .filter(|active| active.unit() == self.unit && active.processor() == processor.get())
            .ok_or(Error::Gone)?;
        Ok(Running {
            local,
            occupancy,
            current: PhantomData,
        })
    }

    pub(super) fn check_wait_context(&self) -> Result<(), Error> {
        if !treaty::cooperative_ready_in(self.native) || !treaty::can_switch() {
            return Err(Error::Protection);
        }
        Ok(())
    }

    pub fn id(&self) -> UnitId {
        self.unit
    }

    pub fn cage(&self) -> Result<Option<CageLocator>, Error> {
        let occupancy = self.occupancy()?;
        with_unit_room(self.units, self.room, |units, room| {
            room.check_occupied(occupancy)?;
            let (binding, _) = units.live(self.unit)?;
            Ok(binding.cage.as_ref().map(CageBinding::reference))
        })
    }

    pub fn cage_source(&self) -> Result<Option<CageSource<'_>>, Error> {
        Ok(self
            .cage()?
            .map(|reference| CageSource::from_current(self, reference)))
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

    /// Allow an accepted local stop interrupt to stop this dispatch while
    /// executing in the half-open native instruction span. A native return
    /// outside the span preserves the current Unit; the caller still owns
    /// ordinary progress and any unsettled timer effects.
    ///
    /// # Safety
    /// Every execution at these resident instruction addresses during the
    /// original occupancy must allow abandoning its whole Unit stack without
    /// leaving guards, live external borrows or owed cleanup. The original
    /// installed handler, native execution profile and processor-local
    /// controls must remain valid while the permission is live. The native
    /// unmask must order this publication before an IRQ can be delivered, for
    /// example by using an assembly unmask with a compiler memory clobber.
    /// A switch or terminal return closes this permission.
    pub unsafe fn allow_stop_in(&mut self, span: Range<usize>) -> Result<Occupancy, Error> {
        if self.funded.is_some() {
            return Err(Error::Unsupported);
        }
        if !treaty::cooperative_ready_in(self.native) || !treaty::can_switch() {
            return Err(Error::Protection);
        }
        // The integer-only stop contract cannot abandon a native segment.
        if self.segment_terminal.is_some() {
            return Err(Error::Unsupported);
        }
        let running = self.running()?;
        with_unit_room(self.units, self.room, |units, room| {
            if units.live(self.unit)?.0.stoppable {
                return Err(Error::Unsupported);
            }
            Ok(room.check_occupied(running.occupancy)?)
        })?;
        running
            .local
            .allow_stop_in(span)
            .then_some(running.occupancy)
            .ok_or(Error::State)
    }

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
        if !treaty::page_fault_supported()
            || self.funded.is_some()
            || self.segment_terminal.is_some()
            || self.native.is_none_or(|n| n.root().is_none())
        {
            return Err(Error::Unsupported);
        }
        if !treaty::cooperative_ready_in(self.native) || !treaty::can_switch() {
            return Err(Error::Protection);
        }
        let running = self.running()?;
        let continuation = with_unit_room(self.units, self.room, |units, room| {
            room.check_occupied(running.occupancy)?;
            let (binding, continuation) = units.live(self.unit)?;
            if binding.memory.reference().is_none() || binding.extension.is_some() {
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

    /// Yield the processor. Success is returned after a new dispatch resumes this
    /// continuation.
    pub fn yield_now(&mut self) -> Result<(), Error> {
        if self.funded.is_some() {
            return Err(Error::Unsupported);
        }
        self.leave(None)
    }

    fn leave(&self, end: Option<u64>) -> Result<(), Error> {
        if !treaty::cooperative_ready_in(self.native) {
            return Err(Error::Unsupported);
        }
        if !treaty::can_switch() {
            return Err(Error::Protection);
        }
        let Running {
            local, occupancy, ..
        } = self.running()?;
        let context = with_unit_room(self.units, self.room, |units, room| {
            if let Some(context) = units.stopping_stack(self.unit)? {
                room.request_leave(occupancy, LeaveDestination::Release)?;
                return Ok(context);
            }
            let (_, context) = units.live(self.unit)?;
            let destination = if end.is_some() {
                LeaveDestination::Release
            } else {
                LeaveDestination::Ready
            };
            room.request_leave(occupancy, destination)?;
            if let Some(value) = end {
                units
                    .begin_end(self.unit, End::Returned { value })
                    .expect("validated live Unit");
            }
            Ok(context)
        })?;
        // The returning continuation does not use the previous local
        // execution handle or occupancy after the actual machine transfer.
        unsafe { local.leave(occupancy, context) };
        self.admit_resumed()
    }

    pub(super) fn admit_resumed(&self) -> Result<(), Error> {
        if self.stoppable {
            self.resume_with(|_| Ok(()))?;
        }
        Ok(())
    }

    /// A real transfer has put this continuation back on a processor.
    /// Consume any saved result under the same decision which admits its
    /// return to Kernel code. STOP may have won between Occupy and the switch.
    pub(super) fn resume_with<R>(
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

    /// Wait for a deadline in this fixed processor's Sign clock domain.
    /// Success follows a trustworthy local sample reaching the original target.
    ///
    /// # Safety
    /// The resident dispatcher retains this exact Sign and its original
    /// comparator. It must be able to service every accepted wait, even
    /// while this Unit is off the processor, and keep a valid native wake path.
    /// In the single-dispatcher funded profile the admitted stop bounds cover
    /// the masked Arm, including all Turn acquisition, release and failure
    /// paths. Exclude competing access during that prefix. In a shared scope
    /// the bounds cover the local Meter handoff and actual machine departure.
    /// Use the original Sign with `vacate_funded_with_sign` after departure.
    pub unsafe fn wait_until<const N: usize>(
        &mut self,
        sign: &Sign<'_, N, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<(), Error> {
        wait_until(self, sign, deadline)
    }
}

#[cfg_attr(
    not(limen_target),
    expect(
        dead_code,
        reason = "the native first-entry trampoline consumes this exact dispatch record"
    )
)]
pub(super) struct Start {
    pub(super) native: Option<crate::metal::memory::mmu::treaty::Context>,
    pub(super) terminal: Terminal,
    pub(super) units: &'static UnitPool,
    pub(super) room: &'static Room,
    pub(super) dispatchers: &'static [Dispatcher<Occupancy>],
    pub(super) entry: Entry,
    pub(super) funded: Option<FundEntry>,
    pub(super) segment: bool,
    pub(super) stoppable: bool,
}

#[cfg(limen_target)]
pub(super) extern "C" fn start(argument: *const ()) -> ! {
    // On first entry this points to the suspended dispatcher's live Start.
    let start = unsafe { argument.cast::<Start>().read() };
    let (_, local) = local(start.dispatchers).expect("attached processor");
    let unit = local.running().expect("authorized Kernel Unit").unit();
    let mut current = Current {
        native: start.native,
        units: start.units,
        room: start.room,
        dispatchers: start.dispatchers,
        unit,
        local: PhantomData,
        stoppable: start.stoppable,
        funded: start.funded,
        segment_terminal: start.segment.then_some(start.terminal),
    };
    if let Err(error) = current.admit_resumed() {
        start.terminal.reject(format_args!(
            "FAIL Limen execution: initial entry {error:?}\n"
        ));
    }
    let value = (start.entry)(&mut current);
    if start.funded.is_some() {
        fund::end(&current, start.terminal, value);
    }
    if let Err(error) = current.leave(Some(value)) {
        start.terminal.reject(format_args!(
            "FAIL Limen execution: terminal leave {error:?}\n"
        ));
    }
    start.terminal.reject(format_args!(
        "FAIL Limen execution: terminal continuation resumed\n"
    ))
}
