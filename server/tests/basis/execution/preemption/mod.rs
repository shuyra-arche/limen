//! The same FIFO executes a timer-preemptible Unit and a cooperative peer.

mod delivery;
mod stop;

use core::{
    ops::Range,
    sync::atomic::{AtomicU8, Ordering},
    time::Duration,
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use {
    limen_server::{
        basis::{
            room::Occupancy,
            unit::{End, Lifecycle},
        },
        cross::park::Schedule,
    },
    metal::{
        chrono::treaty::Deadline,
        interrupt::treaty::{Reminder, TimerReceipt},
        processor::treaty::Preemption,
    },
};

static STAGE: AtomicU8 = AtomicU8::new(0);
static OUTSIDE_WAIT: AtomicU8 = AtomicU8::new(1);
static FIRST_DECLINED: AtomicU8 = AtomicU8::new(1);
// Initialized on the resident dispatcher with IRQs masked. Only this
// processor reads it, from the installed non-nesting timer hook.
static mut NEXT_WAIT: Option<Deadline<'static>> = None;
static A_WAIT: AtomicU8 = AtomicU8::new(1);
static B_WAIT: AtomicU8 = AtomicU8::new(1);

pub(super) fn schedule<T: Reminder>(runtime: &'static Resident, timer: &mut T, interval: Duration)
where
    T::Failure: core::fmt::Debug,
{
    let (clock, _) = super::super::tick_sources();
    let mut pass = |deadline| {
        super::super::tick_deadline::schedule(runtime, &delivery::SET, timer, deadline).unwrap()
    };
    // Even with Ready work an expired appointment must not dispatch.
    assert!(matches!(pass(clock.deadline(0)), Schedule::Recheck));

    // A descheduled guest can miss consecutive appointments. Require
    // expiry on every Recheck and keep the finite wait service bound.
    assert!(!interval.is_zero());
    let start = clock.sample().unwrap();
    let mut sample = start;
    loop {
        let deadline = sample.after(interval).unwrap();
        match pass(deadline) {
            Schedule::Dispatch { next_wait } => {
                unsafe { (&raw mut NEXT_WAIT).write(next_wait) };
                return;
            }
            Schedule::Recheck => {
                sample = clock.sample().unwrap();
                assert!(
                    sample.count() >= clock.count_for(deadline).unwrap(),
                    "unexpected recheck before the preemption deadline"
                );
                assert!(
                    sample.elapsed_since(start).unwrap()
                        < super::super::tick_deadline::SERVICE_LIMIT,
                    "Ready work requires an armed dispatch"
                );
            }
            Schedule::Idle(_) => panic!("the preemption peer is Ready"),
            Schedule::AwaitInterrupt => panic!("the original interrupt still needs reception"),
        }
    }
}

pub(super) fn receipt(
    execution: &Resident,
    receipt: TimerReceipt<'_>,
    mut retry: impl FnMut(&TimerReceipt<'_>, Duration, Option<Deadline<'static>>) -> bool,
) {
    match STAGE.load(Ordering::Acquire) {
        0 => {
            // The registered prefix ends immediately after IRQ enable. All
            // possible interrupt return PCs lie outside that prefix.
            assert_eq!(execution.dispatchers.request_preempt(receipt), Ok(false));
            OUTSIDE_WAIT.store(0, Ordering::Release);
        }
        1 => match execution.dispatchers.preempt(receipt).unwrap() {
            Preemption::Retry(receipt) => {
                let wait = unsafe { (&raw const NEXT_WAIT).read() };
                // Invalid intervals consume neither the receipt nor the
                // ability to settle this exact expiry and program its retry.
                assert!(!retry(&receipt, Duration::ZERO, wait));
                assert!(retry(&receipt, Duration::from_millis(40), wait));
                assert!(!retry(&receipt, Duration::from_secs(2), wait));
                FIRST_DECLINED.store(0, Ordering::Release);
            }
            Preemption::ReturnRequested => assert_eq!(FIRST_DECLINED.load(Ordering::Acquire), 0),
            Preemption::Inactive => panic!("registered entry lost its scheduling span"),
        },
        4 => assert_eq!(execution.dispatchers.request_preempt(receipt), Ok(true)),
        2 => {
            // B executes exactly the same machine instructions, but only A
            // registered the span. B must return directly from this IRQ.
            assert_eq!(execution.dispatchers.request_preempt(receipt), Ok(false));
            B_WAIT.store(0, Ordering::Release);
        }
        _ => panic!("unexpected timer interrupt"),
    }
}

fn outside(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    super::preemption_wait(&OUTSIDE_WAIT);
    assert_eq!(current.occupancy().unwrap(), original);
    0
}

fn first(current: &mut Current) -> u64 {
    let original = current.occupancy().unwrap();
    assert_eq!(STAGE.swap(1, Ordering::AcqRel), 0);
    // The first accepted tick is outside the registered PC range. Stay in
    // this occupancy and enter that range only when the IRQ armed a retry.
    super::wait_outside(&FIRST_DECLINED);
    super::preemption_wait(&A_WAIT);
    let resumed = current.occupancy().unwrap();
    assert_eq!(original.admission(), resumed.admission());
    assert_eq!(original.processor(), resumed.processor());
    assert_ne!(original, resumed);
    assert_eq!(STAGE.swap(3, Ordering::AcqRel), 2);
    delivery::receive(current);
    0xa
}

fn peer(current: &mut Current) -> u64 {
    assert_eq!(STAGE.swap(2, Ordering::AcqRel), 1);
    super::preemption_wait(&B_WAIT);
    A_WAIT.store(0, Ordering::Release);
    current.yield_now().unwrap();
    assert_eq!(STAGE.swap(4, Ordering::AcqRel), 3);
    delivery::publish();
    0xb
}

pub(super) fn check(
    execution: &'static Resident,
    span: Range<usize>,
    irq_enabled: usize,
    mut dispatch_with_timer: impl FnMut(&dyn Fn() -> Occupancy) -> Occupancy,
) {
    let vacate = |leave| {
        assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
    };
    let prefix = span.start..irq_enabled;
    assert!(prefix.start < prefix.end && prefix.end < span.end);
    let outside = unsafe {
        limen_server::cross::founding::create_preemptible(&execution.units, outside, prefix)
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, outside).unwrap();
    let next = || enter(execution);
    let returned = dispatch_with_timer(&next);
    assert_eq!(returned.unit(), outside);
    vacate(returned);
    ending::finish_end(&execution.units, &execution.room, outside).unwrap();
    assert_eq!(
        execution.units.reap(outside),
        Ok(End::Returned { value: 0 })
    );

    let (sender, publication) = delivery::open();
    let a = unsafe {
        limen_server::cross::founding::create_preemptible(&execution.units, first, span.clone())
    }
    .unwrap();
    let b = unsafe { limen_server::cross::founding::create(&execution.units, peer) }.unwrap();
    let a_admission = admission::submit(&execution.units, &execution.room, a).unwrap();
    let b_admission = admission::submit(&execution.units, &execution.room, b).unwrap();

    let stopped = dispatch_with_timer(&|| {
        // Even the exact range cannot replace A's registered timer contract.
        assert_eq!(
            unsafe {
                occupancy_entry::enter_recoverable(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal,
                    span.clone(),
                )
            },
            Err(OccupancyError::Unsupported)
        );
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        next()
    });
    assert_eq!((stopped.unit(), stopped.admission()), (a, a_admission));
    assert_eq!(execution.units.lifecycle(a), Ok(Lifecycle::Living));
    assert_eq!(STAGE.load(Ordering::Acquire), 1);
    vacate(stopped);

    let yielded = dispatch_with_timer(&next);
    assert_eq!((yielded.unit(), yielded.admission()), (b, b_admission));
    assert_eq!(yielded.processor(), stopped.processor());
    assert_eq!(execution.units.lifecycle(b), Ok(Lifecycle::Living));
    assert_eq!(STAGE.load(Ordering::Acquire), 2);
    vacate(yielded);

    let waiting = enter(execution);
    assert_eq!(waiting.unit(), a);
    assert_eq!(waiting.admission(), a_admission);
    assert_ne!(waiting, stopped);
    vacate(waiting);
    assert_eq!(delivery::service(execution), 0);

    let finish = |prior: Occupancy, value| {
        let returned = enter(execution);
        assert_eq!(returned.unit(), prior.unit());
        assert_eq!(returned.admission(), prior.admission());
        assert_eq!(returned.processor(), prior.processor());
        assert_ne!(returned, prior);
        vacate(returned);
        ending::finish_end(&execution.units, &execution.room, returned.unit()).unwrap();
        assert_eq!(
            execution.units.reap(returned.unit()),
            Ok(End::Returned { value })
        );
    };
    finish(yielded, 0xb);
    // The accepted message outlives both its sender and the revoked Push grant.
    delivery::revoke(sender);
    assert_eq!(delivery::service(execution), 1);
    assert_eq!(delivery::service(execution), 0);
    finish(waiting, 0xa);
    delivery::close(publication);
    assert_eq!(STAGE.load(Ordering::Acquire), 4);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    stop::check(execution, span, &mut dispatch_with_timer);
}

fn enter(execution: &'static Resident) -> Occupancy {
    occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("queued Unit")
}
