//! Resident dispatcher admission, occupancy and local departure state.

use crate::memory::mmu::treaty::Context as NativeContext;
use core::{
    cell::Cell,
    marker::PhantomData,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

use crate::{
    interrupt::treaty::TimerReceipt,
    processor::{
        execution::runtime::request_return,
        executor::local::{
            self,
            stack::{Stack, StackExtent},
        },
        treaty::{
            DispatchError, Interrupt, PageFaultOrigin, ProcessorId, Terminal, can_switch,
            execution::{NativeSwitch, current, current_in_interrupt, interrupt_dispatcher},
            try_current_processor,
        },
    },
};

use super::{
    accounting::Accounting,
    backend::{continuation::Saved, cooperative},
    continuation::Continuation,
    departure::{Departure, DispatchSet, LeaveReceipt, TimerRecovery},
};

/// Result of offering an accepted native reminder to ordinary execution.
pub enum Preemption<'frame> {
    /// Native return was selected. Only the resident dispatcher can publish
    /// Leave after it actually resumes on its own stack.
    ReturnRequested,
    /// No registered ordinary scheduling span is active.
    Inactive,
    /// The capture did not qualify for the appointed span. The original receiver
    /// can renew its one-shot wake using this still-live capture.
    Retry(TimerReceipt<'frame>),
}

/// Resident storage for the machine records, supplied by the trusted image.
pub struct Dispatchers<Occupancy, const CAPACITY: usize> {
    records: [Dispatcher<Occupancy>; CAPACITY],
}

impl<Occupancy, const CAPACITY: usize> Dispatchers<Occupancy, CAPACITY> {
    pub const fn new() -> Self {
        Self {
            records: [const { Dispatcher::new() }; CAPACITY],
        }
    }

    /// Construct a fully funded resident set from exclusive image materials.
    pub const fn resident(stacks: &'static mut [Stack<DISPATCH_BYTES>; CAPACITY]) -> Self {
        let mut set = Self::new();
        let mut i = 0;
        while i < CAPACITY {
            set.records[i].supplied_stack = Some(stacks[i].extent());
            i += 1;
        }
        set
    }

    /// Reserve the original Minor for its own non-returning dispatcher entry.
    /// No reference to the live stack's bytes is formed here.
    pub fn supply_minor(
        &mut self,
        index: usize,
        minor: &'static crate::processor::treaty::Minor,
    ) -> bool {
        let Some(record) = self.records.get_mut(index) else {
            return false;
        };
        if record.supplied_stack.is_some() || minor.stack_range().len() != DISPATCH_BYTES {
            return false;
        }
        record.supplied_stack = Some(minor.dispatch_extent());
        record.minor = Some(minor);
        true
    }

    /// Dedicate an independent, single-use terminal stack to this position.
    pub fn supply_panic(
        &mut self,
        index: usize,
        stack: &'static mut Stack<{ crate::processor::treaty::stack::PANIC }>,
    ) -> Result<(), &'static mut Stack<{ crate::processor::treaty::stack::PANIC }>> {
        let Some(record) = self.records.get_mut(index) else {
            return Err(stack);
        };
        if record.panic.is_some() {
            return Err(stack);
        }
        record.panic = Some(stack.extent());
        Ok(())
    }

    /// Slot zero is the major's own Minor. All other records belong to
    /// exact resident launch descriptors, independent of arrival order.
    pub fn prepare_runtime(&mut self, major: ProcessorId) -> bool {
        if CAPACITY == 0 || !self.runtime_ready() {
            return false;
        }
        self.records[0].major = Some(major);
        true
    }

    fn runtime_ready(&self) -> bool {
        self.complete()
            && self.records.iter().enumerate().all(|(index, record)| {
                record.minor.is_some() == (index != 0)
                    && record.panic.is_some()
                    && record.stack_range().len() == DISPATCH_BYTES
            })
    }

    pub fn complete(&self) -> bool {
        self.records.iter().enumerate().all(|(i, record)| {
            let Some(stack) = &record.supplied_stack else {
                return false;
            };
            let range = stack.range();
            self.records[..i].iter().all(|prior| {
                let other = prior.stack_range();
                range.end <= other.start || other.end <= range.start
            })
        })
    }

    /// Supply a resident dispatcher stack before binding this set.
    /// Rejection returns the original exclusive platform storage.
    pub fn supply<const BYTES: usize>(
        &mut self,
        index: usize,
        storage: &'static mut Stack<BYTES>,
    ) -> Result<(), &'static mut Stack<BYTES>> {
        let Some(record) = self.records.get_mut(index) else {
            return Err(storage);
        };
        if BYTES < DISPATCH_BYTES || record.supplied_stack.is_some() {
            return Err(storage);
        }
        record.supplied_stack = Some(storage.extent());
        Ok(())
    }

    pub fn bind(&'static mut self) -> DispatchSet<Occupancy> {
        assert!(self.complete(), "incomplete dispatcher supply");
        DispatchSet {
            records: &self.records,
        }
    }
}

impl<Occupancy, const CAPACITY: usize> Default for Dispatchers<Occupancy, CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

/// The trusted runtime entry and its input in permanent storage.
pub struct RuntimeEntry<T: 'static> {
    entry: fn(&'static T) -> !,
    input: T,
}

impl<T: 'static> RuntimeEntry<T> {
    pub const fn new(entry: fn(&'static T) -> !, input: T) -> Self {
        Self { entry, input }
    }

    pub fn input(&self) -> &T {
        &self.input
    }

    extern "C" fn enter(argument: *const ()) -> ! {
        // The only caller transfers a static reference to this original entry.
        let runtime = unsafe { &*argument.cast::<Self>() };
        (runtime.entry)(&runtime.input)
    }
}

impl<Occupancy: 'static> DispatchSet<Occupancy> {
    /// A translated startup CPU must still have the exact root and stack
    /// selected by its own permanent launch before Room attachment.
    pub fn on_mapped_minor(&self) -> bool {
        #[cfg(target_arch = "riscv64")]
        {
            let Some(id) = try_current_processor() else {
                return false;
            };
            let sp = local::stack_pointer();
            cooperative::masked_integer()
                && self.records.iter().any(|record| {
                    record
                        .minor
                        .is_some_and(|minor| minor.running_on(id.get(), sp) && minor.active_root())
                })
        }
        #[cfg(not(target_arch = "riscv64"))]
        {
            false
        }
    }

    /// Transfer once to the current Executor's resident dispatcher stack.
    /// The entry can then attach this Executor to Room. Success never returns.
    ///
    /// # Safety
    /// The trusted dispatch loop and its callees must fit the supplied stack
    /// and preserve the native profile and local entry. Before switching,
    /// settle or transfer all obligations of the abandoned frames. The owner
    /// of the boot material must establish its independent retirement evidence.
    pub unsafe fn run<T>(&self, entry: &'static RuntimeEntry<T>) -> Result<!, DispatchError> {
        unsafe { self.run_in(None, entry) }
    }

    /// Transfer to the permanent dispatcher stack of an already admitted
    /// Metal context without creating a Room or a Nest relationship.
    ///
    /// # Safety
    /// The caller retains the actual original installation owner, exact
    /// dispatcher stack and executable mappings. The context is only a
    /// readback key, not ownership. Settle or transfer abandoned-frame
    /// obligations before this nonreturning switch, as for run.
    pub unsafe fn run_in_context<T>(
        &self,
        context: NativeContext,
        entry: &'static RuntimeEntry<T>,
    ) -> Result<!, DispatchError> {
        unsafe { self.run_in(Some(context), entry) }
    }

    /// Enter only while the supplied, previously admitted native Context
    /// still matches the actual local controls.
    ///
    /// # Safety
    /// As for run. The caller retains the original context through entry
    /// and the resident dispatcher stack and its executable paths are
    /// already mapped there.
    unsafe fn run_in<T>(
        &self,
        context: Option<NativeContext>,
        entry: &'static RuntimeEntry<T>,
    ) -> Result<!, DispatchError> {
        try_current_processor().ok_or(DispatchError::Context)?;
        if !cooperative_ready_in(context) && !(context.is_none() && self.on_mapped_minor()) {
            return Err(DispatchError::Unsupported);
        }
        if !can_switch() {
            return Err(DispatchError::Context);
        }
        unsafe {
            start_dispatcher(
                self.records,
                RuntimeEntry::<T>::enter,
                core::ptr::from_ref(entry).cast(),
            )
        }
    }
}

impl<Occupancy: Copy + Eq + 'static> DispatchSet<Occupancy> {
    /// Check the actual resident stack before looking for a Nest-bound Unit.
    /// Its native execution profile is qualified against the selected Unit.
    pub fn resident_dispatcher(
        &self,
    ) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), DispatchError> {
        try_current_processor().ok_or(DispatchError::Context)?;
        let (processor, local) = current(self.records).ok_or(DispatchError::Unsupported)?;
        if !can_switch() {
            return Err(DispatchError::Context);
        }
        if !local.on_dispatcher_stack() {
            return Err(if local.running().is_some() {
                DispatchError::Busy
            } else {
                DispatchError::Context
            });
        }
        Ok((processor, local))
    }

    /// Observe the extent of the current resident dispatcher stack. This
    /// does not confer ownership or authorize access to another processor.
    pub fn resident_stack_range(&self) -> Result<Range<usize>, DispatchError> {
        let (_, local) = self.resident_dispatcher()?;
        Ok(local.record.stack_range())
    }

    /// Recover the original locally prepared opportunity on its resident
    /// dispatcher stack. This is not native entry or departure evidence.
    pub fn pending_preparation(&self) -> Result<Option<Occupancy>, DispatchError> {
        Ok(self.resident_dispatcher()?.1.prepared())
    }

    pub fn pending_leave(&self) -> Result<Option<Occupancy>, DispatchError> {
        try_current_processor().ok_or(DispatchError::Context)?;
        Ok(current(self.records)
            .ok_or(DispatchError::Unsupported)?
            .1
            .stopped()
            .map(LeaveReceipt::occupancy))
    }

    /// Select the dispatcher as the return target of the accepted local timer.
    /// The IRQ handler retains any unfinished native acknowledgement. A stale
    /// occupancy, unaccepted interrupt or instruction outside the allowed span
    /// leaves the original Unit frame unchanged. Only the resumed dispatcher
    /// can publish the corresponding Leave receipt.
    pub fn request_stop(
        &self,
        mut receipt: TimerReceipt<'_>,
        occupancy: Occupancy,
    ) -> Result<(), DispatchError> {
        let local = current_in_interrupt(self.records, &receipt).ok_or(DispatchError::Context)?;
        if local.running() != Some(occupancy) {
            return Err(DispatchError::Gone);
        }
        local
            .request_stop(occupancy, &mut receipt)
            .then_some(())
            .ok_or(DispatchError::Unsupported)
    }

    /// Apply an accepted scheduling tick to the interrupted ordinary Unit.
    /// Only the PC span appointed by `create_preemptible` permits capture.
    /// The resident dispatcher publishes Leave after native return. A false
    /// result leaves the current frame running. The timer owner handles
    /// acknowledgement, rearming and its own scheduling policy.
    pub fn request_preempt(&self, receipt: TimerReceipt<'_>) -> Result<bool, DispatchError> {
        Ok(matches!(
            self.preempt(receipt)?,
            Preemption::ReturnRequested
        ))
    }

    /// Offer the tick and preserve its original receiver evidence when a
    /// registered Unit continues outside its appointed PC range.
    pub fn preempt<'frame>(
        &self,
        mut receipt: TimerReceipt<'frame>,
    ) -> Result<Preemption<'frame>, DispatchError> {
        let local = current_in_interrupt(self.records, &receipt).ok_or(DispatchError::Context)?;
        let Stop::Allowed {
            retain: Some(TimerRecovery::SchedulingTick(_)),
            ..
        } = local.record.stop.get()
        else {
            return Ok(Preemption::Inactive);
        };
        let Some(occupancy) = local.running() else {
            return Ok(Preemption::Inactive);
        };
        if local.request_stop(occupancy, &mut receipt) {
            Ok(Preemption::ReturnRequested)
        } else {
            Ok(Preemption::Retry(receipt))
        }
    }

    /// Park the faulting instruction only inside the original Unit's
    /// explicitly recoverable span. The report becomes visible on Leave.
    pub fn retain_page_fault(
        &self,
        fault: crate::processor::treaty::PageFault<'_>,
    ) -> Result<Occupancy, DispatchError> {
        let report = fault.report();
        let slot =
            local::interrupt_cooperative_slot(self.records.as_ptr().addr(), report.processor)
                .ok_or(DispatchError::Context)?;
        let local = unsafe { self.records.get(slot).ok_or(DispatchError::Gone)?.local() };
        let occupancy = local.running().ok_or(DispatchError::Gone)?;
        let Stop::FaultWindow {
            start,
            end,
            continuation,
        } = local.record.stop.get()
        else {
            return Err(DispatchError::Unsupported);
        };
        if !fault.retain(start..end, &local.record.dispatcher, continuation) {
            return Err(DispatchError::Unsupported);
        }
        local
            .record
            .stop
            .set(Stop::Returning(Departure::PageFault(report)));
        Ok(occupancy)
    }

    /// Consume an actual RV64 software interrupt to leave the exact running
    /// occupancy in its admitted discardable span. The sender's notification
    /// alone cannot settle a Leave or release the retained root.
    #[cfg(all(target_arch = "riscv64", limen_firmware = "sbi"))]
    pub fn request_ipi_stop(
        &self,
        receiver: &mut crate::interrupt::riscv64::internal::ipi::Receiver,
        interrupt: Interrupt<'_>,
        occupancy: Occupancy,
    ) -> Result<(), DispatchError> {
        let local = interrupt_dispatcher(self.records, &interrupt).ok_or(DispatchError::Context)?;
        receiver
            .acknowledge_interrupt(&interrupt)
            .map_err(|_| DispatchError::Context)?;
        if local.running() != Some(occupancy) {
            return Err(DispatchError::Gone);
        }
        let Stop::Allowed {
            start,
            end,
            retain: None,
        } = local.record.stop.get()
        else {
            return Err(DispatchError::Unsupported);
        };
        if !super::backend::runtime::request_ipi_return(
            interrupt,
            &(start..end),
            &local.record.dispatcher,
        ) {
            return Err(DispatchError::Unsupported);
        }
        local.record.stop.set(Stop::Returning(Departure::Discarded));
        Ok(())
    }

    /// Accept the original local comparator interrupt for an attached
    /// accounting record. Every active measurement must leave on this receipt.
    pub fn funded_interrupt(
        &self,
        terminal: Terminal,
        interrupt: Interrupt<'_>,
    ) -> Result<bool, DispatchError> {
        let local = interrupt_dispatcher(self.records, &interrupt).ok_or(DispatchError::Context)?;
        let active = local
            .accounting()
            .observed()
            .map_err(|()| DispatchError::Context)?;
        #[cfg(target_arch = "riscv64")]
        if let Some(home) = local
            .accounting()
            .qualification()
            .and_then(|proof| proof.native)
        {
            let native = match (active, local.record.state.get()) {
                (None, _) => Some(home),
                (
                    Some(active),
                    State::Running {
                        occupancy,
                        native: Some(native),
                    },
                ) if active == occupancy && native == home => Some(home),
                (Some(active), State::RunningFundedPeer { occupancy, native })
                    if active == occupancy =>
                {
                    Some(native)
                }
                _ => None,
            };
            let exact = native.is_some_and(|current| current.is_current_on_interrupt(&interrupt));
            if !exact {
                if active.is_some() {
                    terminal.reject(format_args!("FAIL Fund original native context"));
                }
                return Err(DispatchError::Context);
            }
        }
        let mut timer = local
            .accounting()
            .timer()
            .ok_or(DispatchError::Unsupported)?;
        let receipt = match unsafe { timer.accept_interrupt(interrupt) } {
            Ok(None) => return Ok(false),
            Ok(Some(receipt)) => receipt,
            Err(error) => terminal.reject(format_args!("FAIL Fund timer {error:?}")),
        };
        if let Some(active) = active {
            if let Err(error) = self.request_stop(receipt, active) {
                // The comparison may be the only remaining stop coverage.
                terminal.reject(format_args!("FAIL Fund stop {error:?}"));
            }
        }
        Ok(true)
    }
}

pub fn cooperative_ready() -> bool {
    cooperative::ready()
}

/// Qualify a fixed-local ordinary dispatch against the exact installed
/// native controls. Unbound callers retain the established direct profile.
pub fn cooperative_ready_in(context: Option<NativeContext>) -> bool {
    let Some(context) = context else {
        return cooperative_ready();
    };
    #[cfg(target_arch = "riscv64")]
    {
        cooperative::ready_in(context)
    }
    #[cfg(not(target_arch = "riscv64"))]
    {
        context.is_current() && cooperative_ready()
    }
}

/// Select the actual save shape for a stop-eligible local entry. This does
/// not grant timer authority or attest to a Charge or occupation.
pub(crate) fn stop_execution_profile_in(context: Option<NativeContext>) -> bool {
    let Some(context) = context else {
        return cooperative_ready();
    };
    #[cfg(target_arch = "riscv64")]
    {
        cooperative::rooted_stop_floor(context)
    }
    #[cfg(not(target_arch = "riscv64"))]
    {
        let _ = context;
        false
    }
}

#[derive(Clone, Copy)]
enum State<Occupancy> {
    Idle,
    Prepared(Occupancy),
    PreparedPeer(Occupancy),
    Running {
        occupancy: Occupancy,
        native: Option<NativeContext>,
    },
    RunningFundedPeer {
        occupancy: Occupancy,
        native: NativeContext,
    },
    Restoring(LeaveReceipt<Occupancy>),
    Stopped(LeaveReceipt<Occupancy>),
}

use crate::processor::treaty::stack::MINOR as DISPATCH_BYTES;

impl TimerRecovery {
    fn continuation(self) -> &'static Continuation {
        match self {
            Self::Targeted(context) | Self::SchedulingTick(context) => context,
        }
    }
}

#[derive(Clone, Copy)]
enum Stop {
    Closed,
    FaultWindow {
        start: usize,
        end: usize,
        continuation: &'static Continuation,
    },
    Allowed {
        start: usize,
        end: usize,
        retain: Option<TimerRecovery>,
    },
    Returning(Departure),
}

pub struct Dispatcher<Occupancy> {
    reserved: AtomicBool,
    supplied_stack: Option<StackExtent>,
    major: Option<ProcessorId>,
    panic: Option<StackExtent>,
    minor: Option<&'static crate::processor::treaty::Minor>,
    dispatcher: Continuation,
    state: Cell<State<Occupancy>>,
    stop: Cell<Stop>,
    accounting: Accounting<Occupancy>,
}

// Only the LocalExecution for the matching Executor accesses the
// dispatcher and state. A suspended Unit never uses its old LocalExecution again.
unsafe impl<Occupancy: Send> Sync for Dispatcher<Occupancy> {}

pub struct LocalExecution<'a, Occupancy> {
    record: &'a Dispatcher<Occupancy>,
    local: PhantomData<*mut ()>,
}

impl<Occupancy> Dispatcher<Occupancy> {
    pub(in crate::processor) const fn new() -> Self {
        Self {
            reserved: AtomicBool::new(false),
            supplied_stack: None,
            major: None,
            panic: None,
            minor: None,
            dispatcher: Continuation::new(),
            state: Cell::new(State::Idle),
            stop: Cell::new(Stop::Closed),
            accounting: Accounting::new(),
        }
    }

    fn stack_range(&self) -> Range<usize> {
        self.supplied_stack
            .as_ref()
            .expect("bound dispatcher stack")
            .range()
    }

    /// The caller has established that this record belongs to the current Executor.
    pub(in crate::processor) unsafe fn local(&self) -> LocalExecution<'_, Occupancy> {
        LocalExecution {
            record: self,
            local: PhantomData,
        }
    }
}

/// Bind one permanent machine record and transfer to its own stack.
///
/// The caller has verified ordinary entry and excluded local interruption.
/// The entry and argument must remain resident across the stack switch.
pub(crate) unsafe fn start_dispatcher<Occupancy: 'static>(
    records: &'static [Dispatcher<Occupancy>],
    entry: extern "C" fn(*const ()) -> !,
    argument: *const (),
) -> Result<!, DispatchError> {
    if local::cooperative_bound() {
        return Err(DispatchError::Bound);
    }
    let processor = try_current_processor().ok_or(DispatchError::Context)?;
    let sp = local::stack_pointer();
    // A launched Minor can never take another CPU's storage, even if it
    // reaches this point before the major. A borrowed startup stack is
    // eligible only for its own verified current processor and actual SP.
    let own = records.iter().position(|record| {
        record
            .minor
            .is_some_and(|minor| minor.running_on(processor.get(), sp))
    });
    let slot = records
        .iter()
        .enumerate()
        .position(|(index, record)| {
            if !match own {
                Some(slot) => index == slot,
                None => record.minor.is_none() && record.major.is_none_or(|id| id == processor),
            } {
                return false;
            }

            record
                .reserved
                .compare_exchange(false, true, Relaxed, Relaxed)
                .is_ok()
        })
        .ok_or(DispatchError::Capacity)?;
    unsafe { local::bind_cooperative(records.as_ptr().addr(), slot) };
    if let Some(stack) = &records[slot].panic {
        local::ordinary_local()
            .expect("bound executor")
            .arm_panic(stack.top());
    }
    unsafe { Saved::start_stack(records[slot].stack_range().end, entry, argument) }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    pub fn accounting(&self) -> &Accounting<Occupancy> {
        &self.record.accounting
    }

    pub fn on_stack(&self, range: core::ops::Range<usize>) -> bool {
        range.contains(&local::stack_pointer())
    }

    pub fn on_dispatcher_stack(&self) -> bool {
        self.on_stack(self.record.stack_range())
    }

    pub fn running(&self) -> Option<Occupancy> {
        self.running_context().map(|(occupancy, _)| occupancy)
    }

    /// Observe the original local execution and its exact admitted context
    /// together. A saved continuation does not carry this local authority.
    pub fn running_context(&self) -> Option<(Occupancy, Option<NativeContext>)> {
        match self.record.state.get() {
            State::Running { occupancy, native } => Some((occupancy, native)),
            State::RunningFundedPeer { occupancy, native } => Some((occupancy, Some(native))),
            _ => None,
        }
    }

    pub fn prepared(&self) -> Option<Occupancy> {
        match self.record.state.get() {
            State::Prepared(occupancy) => Some(occupancy),
            _ => None,
        }
    }

    pub fn can_prepare(&self) -> bool {
        matches!(self.record.state.get(), State::Idle)
            && matches!(self.record.stop.get(), Stop::Closed)
            && self.record.accounting.available()
    }

    pub fn prepare(&self, occupancy: Occupancy) {
        assert!(self.can_prepare());
        self.record.state.set(State::Prepared(occupancy));
    }

    pub fn withdraw_prepared(&self, occupancy: Occupancy) {
        assert!(self.prepared() == Some(occupancy));
        self.record.state.set(State::Idle);
    }

    // Commit the entry window, not evidence that a Unit instruction ran.
    pub fn arm_prepared(&self, occupancy: Occupancy, native: NativeContext) {
        assert!(self.prepared() == Some(occupancy));
        self.record.state.set(State::Running {
            occupancy,
            native: Some(native),
        });
    }

    /// Switch the armed cooperative window. The caller owns the checked
    /// continuation and current translation until actual machine departure.
    pub unsafe fn enter_armed(
        &self,
        occupancy: Occupancy,
        context: &Continuation,
        argument: *const (),
    ) {
        assert!(self.running() == Some(occupancy) && can_switch());
        assert!(!unsafe { context.suspended() });
        self.switch(occupancy, |dispatcher| unsafe {
            dispatcher.switch(context, argument)
        });
    }

    pub fn prepare_peer(&self, occupancy: Occupancy) {
        assert!(self.can_prepare());
        self.record.state.set(State::PreparedPeer(occupancy));
    }

    pub fn prepared_peer(&self, occupancy: Occupancy) -> bool {
        matches!(self.record.state.get(), State::PreparedPeer(exact) if exact == occupancy)
    }

    pub fn arm_peer(&self, occupancy: Occupancy, native: NativeContext) {
        assert!(self.prepared_peer(occupancy));
        self.record.state.set(State::Running {
            occupancy,
            native: Some(native),
        });
    }

    /// Enter the exact target after the original K Meter has started. The
    /// caller owns the installed peer and the checked native stop span.
    pub unsafe fn enter_funded_peer(
        &self,
        occupancy: Occupancy,
        native: NativeContext,
        context: &'static Continuation,
        argument: *const (),
        span: Option<Range<usize>>,
    ) {
        assert!(can_switch());
        assert!(matches!(self.record.state.get(), State::Idle));
        assert!(matches!(self.record.stop.get(), Stop::Closed));
        assert!(self.accounting().observed() == Ok(Some(occupancy)));
        let saved = if let Some(span) = span {
            self.record.stop.set(Stop::Allowed {
                start: span.start,
                end: span.end,
                retain: Some(TimerRecovery::Targeted(context)),
            });
            unsafe { context.take_suspension() }
        } else {
            assert!(!unsafe { context.suspended() });
            None
        };
        self.record
            .state
            .set(State::RunningFundedPeer { occupancy, native });
        self.switch_peer(occupancy, |dispatcher| unsafe {
            match saved {
                Some(frame) => frame.resume(dispatcher),
                None => dispatcher.switch(context, argument),
            }
        });
    }

    /// The original caller retains the predecessor and the actual installed
    /// target until both native execution and translation have returned.
    pub unsafe fn enter_peer(
        &self,
        occupancy: Occupancy,
        context: &Continuation,
        argument: *const (),
    ) {
        assert!(self.running() == Some(occupancy) && can_switch());
        assert!(!unsafe { context.suspended() });
        self.switch_peer(occupancy, |dispatcher| unsafe {
            dispatcher.switch(context, argument)
        });
    }

    fn switch_peer(&self, occupancy: Occupancy, enter: impl FnOnce(&Continuation)) {
        enter(&self.record.dispatcher);
        // Receipt is real, but ordinary Room settlement is still closed
        // until this processor proves the predecessor is current again.
        self.record
            .state
            .set(State::Restoring(self.receipt(occupancy)));
    }

    pub fn release_peer(&self, occupancy: Occupancy) -> bool {
        match self.record.state.get() {
            State::Restoring(receipt) if receipt.occupancy() == occupancy => {
                self.record.state.set(State::Stopped(receipt));
                true
            }
            State::PreparedPeer(exact) if exact == occupancy => {
                self.record.state.set(State::Idle);
                false
            }
            _ => unreachable!("exact peer occupation on its original processor"),
        }
    }

    /// The caller holds the exact execution occupancy. Its live kernel stack
    /// and continuation must persist until the caller settles the receipt.
    pub unsafe fn enter(
        &self,
        occupancy: Occupancy,
        native: Option<NativeContext>,
        context: &Continuation,
        argument: *const (),
    ) {
        // A suspended IRQ frame requires a newly covered entry. A normal
        // cooperative dispatch may only consume its own ABI continuation.
        assert!(!unsafe { context.suspended() });
        self.transfer(occupancy, native, |dispatcher| unsafe {
            dispatcher.switch(context, argument)
        });
    }

    fn transfer(
        &self,
        occupancy: Occupancy,
        native: Option<NativeContext>,
        enter: impl FnOnce(&Continuation),
    ) {
        assert!(matches!(self.record.state.get(), State::Idle));
        assert!(can_switch());
        self.record.state.set(State::Running { occupancy, native });
        self.switch(occupancy, enter);
    }

    fn switch(&self, occupancy: Occupancy, enter: impl FnOnce(&Continuation)) {
        enter(&self.record.dispatcher);
        // The dispatcher is executing on its original stack again. Only now
        // does it publish a Leave receipt for the original occupancy.
        self.record
            .state
            .set(State::Stopped(self.receipt(occupancy)));
    }

    fn receipt(&self, occupancy: Occupancy) -> LeaveReceipt<Occupancy> {
        LeaveReceipt {
            occupancy,
            departure: match self.record.stop.replace(Stop::Closed) {
                Stop::Returning(departure) => departure,
                _ => Departure::Cooperative,
            },
        }
    }

    /// Requires invocation on the stack of this exact running occupancy.
    pub unsafe fn leave(&self, occupancy: Occupancy, context: &Continuation) {
        assert!(self.running() == Some(occupancy));
        assert!(can_switch());
        unsafe { context.switch(&self.record.dispatcher, core::ptr::null()) };
    }

    /// The User frame is retained by its original supervisor continuation.
    /// The caller settled the exact captured expiry against the Fund timer
    /// and holds no protected state across this physical departure.
    pub unsafe fn leave_funded_user_stop(&self, occupancy: Occupancy, context: &Continuation) {
        assert!(self.accounting().observed() == Ok(Some(occupancy)));
        assert!(matches!(self.record.stop.get(), Stop::Closed));
        self.record.stop.set(Stop::Returning(Departure::Suspended));
        unsafe { self.leave(occupancy, context) };
    }

    /// The User trap has already returned to its original supervisor
    /// window. This selects a cooperative departure, not a native frame
    /// that the supervisor fault-resume path could restore.
    #[cfg(target_arch = "riscv64")]
    pub(in crate::processor) unsafe fn depart_user_page_fault(
        &self,
        occupancy: Occupancy,
        context: &Continuation,
        report: crate::processor::treaty::PageFaultReport,
        retained: bool,
    ) -> bool {
        let Some((current, Some(root))) = self.running_context() else {
            return false;
        };
        if current != occupancy
            || report.origin != PageFaultOrigin::User
            || !report.matches_context(root)
            || !matches!(self.record.stop.get(), Stop::Closed)
            || !can_switch()
        {
            return false;
        }
        if retained {
            unsafe { context.retain_user_fault(report) };
        }
        self.record
            .stop
            .set(Stop::Returning(Departure::PageFault(report)));
        unsafe { self.leave(occupancy, context) };
        true
    }

    pub fn stopped(&self) -> Option<LeaveReceipt<Occupancy>> {
        match self.record.state.get() {
            State::Stopped(receipt) => Some(receipt),
            _ => None,
        }
    }

    pub fn settle(&self, receipt: LeaveReceipt<Occupancy>) {
        let stopped = self.stopped().expect("pending Leave receipt");
        assert!(stopped.occupancy() == receipt.occupancy());
        assert_eq!(stopped.departure, receipt.departure);
        self.record.state.set(State::Idle);
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    /// Close the one unused native start opportunity from the dispatcher.
    ///
    /// # Safety
    /// The ordinary caller owns the exact original Room reservation and has
    /// excluded every future start under it. It has never transferred to
    /// the Unit or started charging this occupancy.
    pub(crate) unsafe fn cancel_unstarted(
        &self,
        occupancy: Occupancy,
        native: Option<NativeContext>,
    ) {
        assert!(self.on_dispatcher_stack() && stop_execution_profile_in(native) && can_switch());
        assert!(matches!(self.record.state.get(), State::Idle));
        assert!(matches!(self.record.stop.get(), Stop::Closed));
        self.record.state.set(State::Stopped(LeaveReceipt {
            occupancy,
            departure: Departure::Unused,
        }));
    }

    /// Confirm the original dispatcher after metered preparation that did
    /// not enter a Unit. A different or unconfirmed root cannot open Leave.
    pub fn deny_metered_entry(&self, occupancy: Occupancy) -> bool {
        let Some(native) = self.accounting().qualification().map(|proof| proof.native) else {
            return false;
        };
        if !self.on_dispatcher_stack()
            || !stop_execution_profile_in(native)
            || !can_switch()
            || !matches!(self.record.state.get(), State::Idle)
            || !matches!(self.record.stop.get(), Stop::Closed)
            || self.accounting().observed() != Ok(Some(occupancy))
        {
            return false;
        }
        self.record.state.set(State::Stopped(LeaveReceipt {
            occupancy,
            departure: Departure::PreparationDenied,
        }));
        true
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    /// Check the native return relationship before the Room commits occupancy.
    /// Actual coverage belongs to the trusted dispatcher, not this check.
    ///
    /// # Safety
    /// The caller owns the inactive context and the current local dispatcher.
    pub unsafe fn permits_recovery(&self, context: &Continuation, span: &Range<usize>) -> bool {
        unsafe { self.permits_recovery_in(context, span, None) }
    }

    /// Check a retained stop span under its actual local address profile.
    pub unsafe fn permits_recovery_in(
        &self,
        context: &Continuation,
        span: &Range<usize>,
        native: Option<NativeContext>,
    ) -> bool {
        if span.is_empty()
            || !matches!(self.record.state.get(), State::Idle)
            || !matches!(self.record.stop.get(), Stop::Closed)
        {
            return false;
        }
        let Some(executor) = local::ordinary_local() else {
            return false;
        };
        if executor.runtime().is_none() || !stop_execution_profile_in(native) {
            return false;
        }
        unsafe { context.permits_recovery(executor.identity(), span) }
    }

    /// Qualify the retained integer frame at its exact faulting PC under the
    /// original installed translation controls on this dispatcher.
    pub unsafe fn permits_fault_resume(
        &self,
        continuation: &Continuation,
        report: crate::processor::treaty::PageFaultReport,
        native: NativeContext,
    ) -> bool {
        if !self.on_dispatcher_stack()
            || !cooperative_ready_in(Some(native))
            || !report.matches_context(native)
            || !local::ordinary_local()
                .is_some_and(|p| p.identity() == report.processor && p.runtime().is_some())
            || !matches!(self.record.state.get(), State::Idle)
            || !matches!(self.record.stop.get(), Stop::Closed)
        {
            return false;
        }
        match report.origin {
            PageFaultOrigin::Supervisor => {
                let pc = report.pc.get() as usize;
                pc.checked_add(1).is_some_and(|end| unsafe {
                    continuation.suspended()
                        && continuation.permits_recovery(report.processor, &(pc..end))
                })
            }
            #[cfg(target_arch = "riscv64")]
            PageFaultOrigin::User => unsafe { continuation.holds_user_fault(report) },
            #[cfg(not(target_arch = "riscv64"))]
            PageFaultOrigin::User => false,
        }
    }

    /// The Room and original recovery owners have admitted this saved frame
    /// and the dispatcher exclusively owns its new occupancy.
    pub unsafe fn resume_page_fault(
        &self,
        occupancy: Occupancy,
        continuation: &'static Continuation,
        report: crate::processor::treaty::PageFaultReport,
        native: NativeContext,
    ) {
        assert!(can_switch() && unsafe { self.permits_fault_resume(continuation, report, native) });
        #[cfg(target_arch = "riscv64")]
        if report.origin == PageFaultOrigin::User {
            unsafe { continuation.release_user_fault(report) };
            self.transfer(occupancy, Some(native), |dispatcher| unsafe {
                dispatcher.switch(continuation, core::ptr::null())
            });
            return;
        }
        let frame = unsafe { continuation.take_suspension() }.expect("original fault");
        let pc = report.pc.get() as usize;
        self.record.stop.set(Stop::FaultWindow {
            start: pc,
            end: pc + 1,
            continuation,
        });
        self.transfer(occupancy, Some(native), |dispatcher| unsafe {
            frame.resume(dispatcher)
        });
    }

    /// Enter this fixed-processor Unit with an admitted recoverable IRQ span.
    ///
    /// The caller owns the exact occupancy and Unit continuation and has
    /// qualified the native return path. Targeted callers also own the
    /// required stop coverage. All saved resources stay valid while suspended.
    /// Every dynamic use of the span must be valid to suspend. The span
    /// and its stack remain resident until final departure is settled.
    pub unsafe fn enter_recoverable(
        &self,
        occupancy: Occupancy,
        native: Option<NativeContext>,
        recovery: TimerRecovery,
        argument: *const (),
        span: Range<usize>,
    ) {
        let context = recovery.continuation();
        assert!(can_switch() && unsafe { self.permits_recovery_in(context, &span, native) });
        let suspended = unsafe { context.take_suspension() };
        self.record.stop.set(Stop::Allowed {
            start: span.start,
            end: span.end,
            retain: Some(recovery),
        });
        self.transfer(occupancy, native, |dispatcher| unsafe {
            match suspended {
                Some(saved) => saved.resume(dispatcher),
                None => dispatcher.switch(context, argument),
            }
        });
    }

    /// The actual owner qualified abandoning the entire incoming stack.
    /// The caller has confirmed original native stop coverage and excluded
    /// an already retained asynchronous frame.
    pub unsafe fn enter_discardable(
        &self,
        occupancy: Occupancy,
        context: &Continuation,
        argument: *const (),
        span: Range<usize>,
    ) {
        assert!(unsafe { self.permits_recovery(context, &span) && !context.suspended() });
        self.record.stop.set(Stop::Allowed {
            start: span.start,
            end: span.end,
            retain: None,
        });
        unsafe { self.enter(occupancy, None, context, argument) };
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'static, Occupancy> {
    pub fn allow_page_fault_in(
        &self,
        span: Range<usize>,
        continuation: &'static Continuation,
    ) -> bool {
        if !crate::processor::treaty::page_fault_supported()
            || span.is_empty()
            || !matches!(self.record.stop.get(), Stop::Closed)
            || local::ordinary_local().and_then(|e| e.runtime()).is_none()
        {
            return false;
        }
        self.record.stop.set(Stop::FaultWindow {
            start: span.start,
            end: span.end,
            continuation,
        });
        true
    }

    pub fn allow_stop_in(&self, span: Range<usize>) -> bool {
        if span.is_empty()
            || !matches!(self.record.stop.get(), Stop::Closed)
            || local::ordinary_local()
                .and_then(|executor| executor.runtime())
                .is_none()
        {
            return false;
        }
        self.record.stop.set(Stop::Allowed {
            start: span.start,
            end: span.end,
            retain: None,
        });
        true
    }

    pub(crate) fn request_stop(
        &self,
        occupancy: Occupancy,
        receipt: &mut TimerReceipt<'_>,
    ) -> bool {
        let Stop::Allowed { start, end, retain } = self.record.stop.get() else {
            return false;
        };
        let continuation = retain.map(TimerRecovery::continuation);
        if self.running() != Some(occupancy)
            || !request_return(
                receipt,
                &(start..end),
                &self.record.dispatcher,
                continuation,
            )
        {
            return false;
        }
        let departure = if retain.is_some() {
            Departure::Suspended
        } else {
            Departure::Discarded
        };
        self.record.stop.set(Stop::Returning(departure));
        true
    }
}
