//! Ordinary admission, occupancy, native departure and receipt settlement.
use super::{
    Accounting, Context, Continuation, Departure, LeaveReceipt, LocalExecution, NativeContext,
    Stop, TimerRecovery, can_switch, local, stop_execution_profile_in,
};
#[cfg(target_arch = "riscv64")]
use crate::processor::treaty::PageFaultOrigin;
use core::ops::Range;

#[derive(Clone, Copy)]
pub(super) enum State<Occupancy> {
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
            dispatcher.enter(context, argument)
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
                None => dispatcher.enter(context, argument),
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
            dispatcher.enter(context, argument)
        });
    }

    fn switch_peer(&self, occupancy: Occupancy, enter: impl FnOnce(&Context)) {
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
            dispatcher.enter(context, argument)
        });
    }

    pub(super) fn transfer(
        &self,
        occupancy: Occupancy,
        native: Option<NativeContext>,
        enter: impl FnOnce(&Context),
    ) {
        assert!(matches!(self.record.state.get(), State::Idle));
        assert!(can_switch());
        self.record.state.set(State::Running { occupancy, native });
        self.switch(occupancy, enter);
    }

    fn switch(&self, occupancy: Occupancy, enter: impl FnOnce(&Context)) {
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
        unsafe { self.record.dispatcher.leave(context) };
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
