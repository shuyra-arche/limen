//! Resident timing and receipts for the original funded dispatcher.

use core::cell::{Ref, RefCell, RefMut};

use crate::metal::{
    chrono::treaty::{LocalTiming, Meter, MeterReceipt, PreparedMeter, Sample, StopBounds},
    interrupt::treaty::{StopFailure, StopTimer},
};

use crate::metal::processor::treaty::{Continuation, LeaveReceipt, LocalExecution};

use crate::metal::memory::mmu::treaty::Context;

type Comparator = &'static mut dyn StopTimer<Failure = StopFailure>;

#[derive(Clone, Copy)]
pub(crate) enum MeterExit {
    #[cfg_attr(
        not(limen_target),
        expect(dead_code, reason = "only an entered Unit can return a value")
    )]
    Returned(u64),
    Deadline(u64),
    #[cfg(limen_target)]
    UserFault {
        pc: Option<u64>,
        page: bool,
    },
    #[cfg(limen_target)]
    UserYielded,
}

struct Active<Occupancy> {
    meter: Meter<'static, Occupancy>,
    context: &'static Continuation,
    result: Option<MeterExit>,
}

pub(crate) struct Closed<Occupancy> {
    pub(crate) receipt: MeterReceipt<Occupancy>,
    pub(crate) result: Option<MeterExit>,
}

enum State<Occupancy> {
    Idle,
    Armed(PreparedMeter<'static, Occupancy>),
    Measuring(Active<Occupancy>),
    Closed(Closed<Occupancy>),
}

pub(crate) struct Accounting<Occupancy> {
    timing: RefCell<Option<Qualification>>,
    timer: RefCell<Option<Comparator>>,
    state: RefCell<State<Occupancy>>,
}

pub(crate) struct Qualification {
    pub(crate) timing: LocalTiming<'static>,
    pub(crate) stop: StopBounds,
    pub(crate) native: Option<Context>,
}

impl<Occupancy> Accounting<Occupancy> {
    #[cfg(limen_target)]
    pub(super) const fn new() -> Self {
        Self {
            timing: RefCell::new(None),
            timer: RefCell::new(None),
            state: RefCell::new(State::Idle),
        }
    }
}

impl<Occupancy: Copy + Eq> Accounting<Occupancy> {
    pub(crate) fn available(&self) -> bool {
        self.timing.borrow().is_none() && self.timer.borrow().is_none() && self.idle()
    }

    pub(crate) fn attach(
        &self,
        timer: Comparator,
        timing: LocalTiming<'static>,
        stop: StopBounds,
        native: Option<Context>,
    ) {
        assert!(self.available());
        *self.timing.borrow_mut() = Some(Qualification {
            timing,
            stop,
            native,
        });
        *self.timer.borrow_mut() = Some(timer);
    }

    pub(crate) fn detach(&self) -> Comparator {
        assert!(self.idle());
        self.timing.borrow_mut().take().expect("attached timing");
        self.timer.borrow_mut().take().expect("attached comparator")
    }

    pub(crate) fn qualification(&self) -> Option<Ref<'_, Qualification>> {
        Ref::filter_map(self.timing.borrow(), Option::as_ref).ok()
    }

    pub(crate) fn timer(&self) -> Option<RefMut<'_, Comparator>> {
        RefMut::filter_map(self.timer.borrow_mut(), Option::as_mut).ok()
    }

    pub(crate) fn idle(&self) -> bool {
        matches!(*self.state.borrow(), State::Idle)
    }

    /// A masked preparation has no admissible interrupt continuation.
    pub(crate) fn observed(&self) -> Result<Option<Occupancy>, ()> {
        match &*self.state.borrow() {
            State::Measuring(active) => Ok(Some(active.meter.occupancy())),
            State::Idle | State::Closed(_) => Ok(None),
            State::Armed(_) => Err(()),
        }
    }

    pub(super) fn arm(&self, occupancy: Occupancy) {
        assert!(self.idle());
        let timing = &self.qualification().expect("original local timing").timing;
        *self.state.borrow_mut() = State::Armed(PreparedMeter::new(timing, occupancy));
    }

    pub(super) fn start(
        &self,
        occupancy: Occupancy,
        context: &'static Continuation,
        sample: Option<Sample<'static>>,
    ) -> Result<(), PreparedMeter<'static, Occupancy>> {
        let mut state = self.state.borrow_mut();
        let State::Armed(prepared) = core::mem::replace(&mut *state, State::Idle) else {
            unreachable!("original armed occupancy");
        };
        assert!(occupancy == prepared.occupancy());
        let meter = match sample {
            Some(sample) => prepared.start(sample)?,
            None => return Err(prepared),
        };
        *state = State::Measuring(Active {
            meter,
            context,
            result: None,
        });
        Ok(())
    }

    pub(super) fn cancel(&self, prepared: PreparedMeter<'static, Occupancy>) {
        assert!(self.idle());
        *self.state.borrow_mut() = State::Closed(Closed {
            receipt: prepared.unused(),
            result: None,
        });
    }

    pub(super) fn record_return(
        &self,
        occupancy: Occupancy,
        result: MeterExit,
    ) -> Option<&'static Continuation> {
        let mut state = self.state.borrow_mut();
        let State::Measuring(active) = &mut *state else {
            return None;
        };
        if active.meter.occupancy() != occupancy || active.result.is_some() {
            return None;
        }
        active.result = Some(result);
        Some(active.context)
    }

    pub(super) fn close(&self, occupancy: Occupancy, sample: Option<Sample<'static>>) {
        let mut state = self.state.borrow_mut();
        let State::Measuring(active) = core::mem::replace(&mut *state, State::Idle) else {
            unreachable!("original measured occupancy");
        };
        assert!(active.meter.occupancy() == occupancy);
        *state = State::Closed(Closed {
            receipt: active.meter.close(sample),
            result: active.result,
        });
    }

    pub(crate) fn closed(&self, occupancy: Occupancy) -> Option<Ref<'_, Closed<Occupancy>>> {
        Ref::filter_map(self.state.borrow(), |state| match state {
            State::Closed(closed) if closed.receipt.occupancy() == occupancy => Some(closed),
            _ => None,
        })
        .ok()
    }

    pub(super) fn acknowledge(&self, occupancy: Occupancy) {
        assert!(self.closed(occupancy).is_some());
        *self.state.borrow_mut() = State::Idle;
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    pub(crate) fn record_metered_exit(
        &self,
        occupancy: Occupancy,
        result: MeterExit,
    ) -> Option<&'static Continuation> {
        if self.running() != Some(occupancy) {
            return None;
        }
        self.accounting().record_return(occupancy, result)
    }

    /// The same Turn has settled the original Room charge and departure.
    pub(crate) fn settle_meter(&self, receipt: LeaveReceipt<Occupancy>) {
        self.accounting().acknowledge(receipt.occupancy());
        self.settle(receipt);
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'_, Occupancy> {
    /// Delivery stays masked from the start decision to native entry or cancellation.
    pub(crate) unsafe fn start_meter(
        &self,
        occupancy: Occupancy,
        context: &'static Continuation,
        native: Option<Context>,
        sample: Option<Sample<'static>>,
    ) -> bool {
        match self.accounting().start(occupancy, context, sample) {
            Ok(()) => true,
            Err(prepared) => {
                unsafe { self.cancel_unstarted(occupancy, native) };
                self.accounting().cancel(prepared);
                false
            }
        }
    }

    pub(crate) fn close_meter(&self, occupancy: Occupancy, sample: Option<Sample<'static>>) {
        assert!(
            self.stopped()
                .is_some_and(|leave| leave.occupancy() == occupancy)
        );
        self.accounting().close(occupancy, sample);
    }
}

impl<Occupancy: Copy + Eq> LocalExecution<'static, Occupancy> {
    pub(crate) fn arm_meter(&self, occupancy: Occupancy) {
        self.accounting().arm(occupancy);
    }
}
