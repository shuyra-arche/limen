//! Retain or discard a live continuation only within its authorized span.
use super::{
    Continuation, Departure, LocalExecution, NativeContext, State, TimerReceipt, TimerRecovery,
    can_switch, cooperative_ready_in, local, stop_execution_profile_in,
};
use crate::processor::{execution::runtime::request_return, treaty::PageFaultOrigin};
use core::ops::Range;

impl TimerRecovery {
    pub(super) fn continuation(self) -> &'static Continuation {
        match self {
            Self::Targeted(context) | Self::SchedulingTick(context) => context,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Stop {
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
                dispatcher.enter(continuation, core::ptr::null())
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
                None => dispatcher.enter(context, argument),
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
