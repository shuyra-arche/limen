//! Resident dispatcher admission, occupancy and local departure state.

use crate::memory::mmu::treaty::Context as NativeContext;
use crate::processor::execution::transfer;
use core::{
    cell::Cell,
    marker::PhantomData,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

use crate::{
    interrupt::treaty::TimerReceipt,
    processor::{
        executor::local::{self, stack::StackExtent},
        treaty::{
            DispatchError, Interrupt, ProcessorId, Terminal, can_switch,
            execution::{current, current_in_interrupt, interrupt_dispatcher},
            try_current_processor,
        },
    },
};

mod context;
mod state;
mod window;
use state::State;
use window::Stop;
mod supply;
pub(in crate::processor::execution) use context::Context;
pub use supply::Dispatchers;

use super::{
    accounting::Accounting,
    backend::cooperative,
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

use super::departure::RuntimeEntry;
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
                    record.launch.is_some_and(|launch| {
                        launch.running_on(id.get(), sp) && launch.active_root()
                    })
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
        let slot = local::interrupt_dispatcher_slot(self.records.as_ptr().addr(), report.processor)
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
    #[cfg(target_arch = "riscv64")]
    pub fn request_ipi_stop(
        &self,
        receiver: &mut crate::interrupt::treaty::reception::ipi::Receiver,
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
    cooperative::ready_in(context)
}

/// Select the actual save shape for a stop-eligible local entry. This does
/// not grant timer authority or attest to a Charge or occupation.
pub(crate) fn stop_execution_profile_in(context: Option<NativeContext>) -> bool {
    let Some(context) = context else {
        return cooperative_ready();
    };
    cooperative::ROOTED_STOP.is_some_and(|qualify| qualify(context))
}

pub struct Dispatcher<Occupancy> {
    reserved: AtomicBool,
    supplied_stack: Option<StackExtent>,
    boot_processor: Option<ProcessorId>,
    panic: Option<StackExtent>,
    launch: Option<&'static crate::processor::treaty::LaunchRecord>,
    dispatcher: Context,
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
            boot_processor: None,
            panic: None,
            launch: None,
            dispatcher: Context::new(),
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
    if local::dispatcher_bound() {
        return Err(DispatchError::Bound);
    }
    let processor = try_current_processor().ok_or(DispatchError::Context)?;
    let sp = local::stack_pointer();
    // A launched peer can never take another CPU's storage, even if it
    // reaches this point before the major. A borrowed startup stack is
    // eligible only for its own verified current processor and actual SP.
    let own = records.iter().position(|record| {
        record
            .launch
            .is_some_and(|launch| launch.running_on(processor.get(), sp))
    });
    let slot = records
        .iter()
        .enumerate()
        .position(|(index, record)| {
            if !match own {
                Some(slot) => index == slot,
                None => {
                    record.launch.is_none()
                        && record.boot_processor.is_none_or(|id| id == processor)
                }
            } {
                return false;
            }

            record
                .reserved
                .compare_exchange(false, true, Relaxed, Relaxed)
                .is_ok()
        })
        .ok_or(DispatchError::Capacity)?;
    unsafe { local::bind_dispatcher(records.as_ptr().addr(), slot) };
    if let Some(stack) = &records[slot].panic {
        local::ordinary_local()
            .expect("bound executor")
            .arm_panic(stack.top());
    }
    unsafe { (transfer::current().start_stack)(records[slot].stack_range().end, entry, argument) }
}
