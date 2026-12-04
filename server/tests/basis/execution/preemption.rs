//! The same FIFO executes a timer-preemptible Unit and a cooperative peer.

#[path = "preemption_stop.rs"]
mod stop;

use core::{
    ops::Range,
    sync::atomic::{AtomicU8, Ordering},
};
use guest::execution::Resident;
use limen_server::{
    basis::{
        room::Occupancy,
        unit::{End, Lifecycle},
    },
    cross::execution::{self as handoff, Current, Error},
    metal::interrupt::treaty::TimerReceipt,
};

static STAGE: AtomicU8 = AtomicU8::new(0);
static OUTSIDE_WAIT: AtomicU8 = AtomicU8::new(1);
static A_WAIT: AtomicU8 = AtomicU8::new(1);
static B_WAIT: AtomicU8 = AtomicU8::new(1);

pub(super) fn receipt(execution: &Resident, receipt: TimerReceipt<'_>) {
    match STAGE.load(Ordering::Acquire) {
        0 => {
            // The registered prefix ends immediately after IRQ enable. All
            // possible interrupt return PCs lie outside that prefix.
            assert_eq!(execution.dispatchers.request_preempt(receipt), Ok(false));
            OUTSIDE_WAIT.store(0, Ordering::Release);
        }
        1 | 4 => assert_eq!(execution.dispatchers.request_preempt(receipt), Ok(true)),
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
    super::preemption_wait(&A_WAIT);
    let resumed = current.occupancy().unwrap();
    assert_eq!(original.admission(), resumed.admission());
    assert_eq!(original.processor(), resumed.processor());
    assert_ne!(original, resumed);
    assert_eq!(STAGE.swap(3, Ordering::AcqRel), 2);
    0xa
}

fn peer(current: &mut Current) -> u64 {
    assert_eq!(STAGE.swap(2, Ordering::AcqRel), 1);
    super::preemption_wait(&B_WAIT);
    A_WAIT.store(0, Ordering::Release);
    current.yield_now().unwrap();
    assert_eq!(STAGE.swap(4, Ordering::AcqRel), 3);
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
        handoff::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leave,
        )
        .unwrap();
    };
    let prefix = span.start..irq_enabled;
    assert!(prefix.start < prefix.end && prefix.end < span.end);
    let outside =
        unsafe { handoff::create_preemptible(&execution.units, outside, prefix) }.unwrap();
    handoff::submit(&execution.units, &execution.room, outside).unwrap();
    let next = || enter(execution);
    let returned = dispatch_with_timer(&next);
    assert_eq!(returned.unit(), outside);
    vacate(returned);
    handoff::finish_end(&execution.units, &execution.room, outside).unwrap();
    assert_eq!(
        execution.units.reap(outside),
        Ok(End::Returned { value: 0 })
    );

    let a = unsafe { handoff::create_preemptible(&execution.units, first, span.clone()) }.unwrap();
    let b = unsafe { handoff::create(&execution.units, peer) }.unwrap();
    let a_admission = handoff::submit(&execution.units, &execution.room, a).unwrap();
    let b_admission = handoff::submit(&execution.units, &execution.room, b).unwrap();

    let stopped = dispatch_with_timer(&|| {
        // Even the exact range cannot replace A's registered timer contract.
        assert_eq!(
            unsafe {
                handoff::enter_recoverable(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    execution.terminal,
                    span.clone(),
                )
            },
            Err(Error::Unsupported)
        );
        assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
        next()
    });
    assert_eq!((stopped.unit(), stopped.admission()), (a, a_admission));
    assert_eq!(execution.units.lifecycle(a), Ok(Lifecycle::Live));
    assert_eq!(STAGE.load(Ordering::Acquire), 1);
    vacate(stopped);

    let yielded = dispatch_with_timer(&next);
    assert_eq!((yielded.unit(), yielded.admission()), (b, b_admission));
    assert_eq!(yielded.processor(), stopped.processor());
    assert_eq!(execution.units.lifecycle(b), Ok(Lifecycle::Live));
    assert_eq!(STAGE.load(Ordering::Acquire), 2);
    vacate(yielded);

    for (prior, value) in [(stopped, 0xa), (yielded, 0xb)] {
        let returned = enter(execution);
        assert_eq!(returned.unit(), prior.unit());
        assert_eq!(returned.admission(), prior.admission());
        assert_eq!(returned.processor(), prior.processor());
        assert_ne!(returned, prior);
        vacate(returned);
        handoff::finish_end(&execution.units, &execution.room, returned.unit()).unwrap();
        assert_eq!(
            execution.units.reap(returned.unit()),
            Ok(End::Returned { value })
        );
    }
    assert_eq!(STAGE.load(Ordering::Acquire), 4);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    stop::check(execution, span, &mut dispatch_with_timer);
}

fn enter(execution: &'static Resident) -> Occupancy {
    handoff::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("queued Unit")
}
