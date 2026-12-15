//! A published User receives Sstc and SBI IRQs and settles an old mailbox hint.

use core::{
    arch::asm,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Release},
    },
    time::Duration,
};

use guest::execution::Resident;
use {
    limen_server::{
        basis::{
            cage::{CageStorage, CloseProgress},
            unit::{End, Lifecycle},
        },
        cross::{
            admission,
            continuation::ending,
            founding::create_user_local,
            occupancy::{entry, leave},
        },
    },
    metal::{
        boot::treaty::write,
        interrupt::treaty::reception::ipi::Receiver,
        processor::treaty::{RuntimeTrap, UserDoorbell, UserIpiStorage, UserTimerStorage},
    },
    metal_riscv64::interrupt::timer::{State, Timer},
};

use super::{shared::Peer, smp, user, window_timer::WindowTimer};

// Sstc can take the peer out of either User wait before SSIP arrives.
// Count those hints separately from the one deliberately issued during Yield.
pub(super) static RECHECKS: AtomicU64 = AtomicU64::new(0);

fn recheck(received: UserDoorbell) {
    let enabled: usize;
    unsafe { asm!("csrr {}, sie", out(reg) enabled, options(nostack, nomem)) };
    assert_eq!(
        enabled, 0,
        "mailbox service runs after both sources are masked"
    );
    let phase = user::published_doorbell_phase();
    let next = match (received, phase.load(Acquire)) {
        (UserDoorbell::BeforeEntry, 1 | 6) => {
            RECHECKS.fetch_add(1, Release);
            return;
        }
        (UserDoorbell::Interrupted, 1) => 2,
        (UserDoorbell::BeforeEntry, 4) => 5,
        (UserDoorbell::Interrupted, 6) => 7,
        (UserDoorbell::OutsideUser, 9) => 10,
        other => panic!("unexpected published mailbox entry: {other:?}"),
    };
    phase.store(next, Release);
}

fn wait_for_older(delivered: u64) {
    smp::await_condition(
        || {
            let pending: usize;
            // Observe only: the other hart raises this through genuine SBI.
            // Only the original receiver will acknowledge it.
            unsafe { asm!("csrr {}, sip", out(reg) pending, options(nostack, nomem)) };
            user::published_doorbell_phase().load(Acquire) == delivered && pending & 2 != 0
        },
        "original software hint pending on the receiving hart",
    );
}

#[inline(never)]
pub(super) fn check(
    execution: &'static Resident,
    input: &Peer,
    trap: &'static RuntimeTrap,
    timer: Timer<'static>,
    receiver: Receiver,
) -> Timer<'static> {
    static SOURCE: UserIpiStorage = UserIpiStorage::EMPTY;
    static TIMER: UserTimerStorage<WindowTimer> = UserTimerStorage::EMPTY;
    static CAGE: CageStorage = CageStorage::new();
    let cage = CAGE.create().unwrap();
    let image = user::published_doorbell_image();
    let phase = user::published_doorbell_phase();
    assert_eq!(phase.load(Acquire), 0);
    let unit = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            input.binding,
            input.permit,
            cage.reference(),
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let lease = unsafe { trap.appoint_user_ipi(&SOURCE, receiver, recheck) }
        .ok()
        .unwrap();
    let initial = user::published_timer_count().load(Acquire);
    let timer = WindowTimer(timer, user::tick);
    let timed = unsafe { trap.appoint_user_timer(&TIMER, timer, Duration::from_millis(15)) }
        .ok()
        .unwrap();
    assert_eq!(lease.observe().unwrap().interruptions, 0);
    assert_eq!(timed.observe().unwrap().completed, 0);

    let enter = || {
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap()
    };
    let [first_wait, second_wait] = user::published_doorbell_waits();
    let yielded = enter();
    assert_eq!(yielded.unit(), unit);
    assert_eq!(yielded.processor(), smp::peer());
    let first = lease.observe().unwrap();
    assert_eq!(first.before_entry, RECHECKS.load(Acquire));
    assert_eq!(first.interruptions, 1);
    assert_eq!(phase.load(Acquire), 2);
    assert!(first_wait.contains(&first.last.unwrap().pc));
    let timer_capture = timed.observe().unwrap();
    assert!(timer_capture.completed > 0);
    let (_, trap_report) = timer_capture.last.unwrap();
    assert_eq!(trap_report.cause, (1 << (usize::BITS - 1)) | 5);
    assert_eq!(
        (trap_report.stack, trap_report.tp, trap_report.gp),
        (image.stack, 0x64, 0x71)
    );
    leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        yielded,
    )
    .unwrap();
    phase.store(3, Release);
    wait_for_older(4);
    assert_eq!(lease.observe(), Some(first));

    let exited = enter();
    assert_eq!(exited.unit(), unit);
    assert_eq!(exited.processor(), smp::peer());
    assert_ne!(exited, yielded);
    assert!(
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            yielded
        )
        .is_err()
    );
    let end = lease.observe().unwrap();
    assert_eq!(end.before_entry, 1 + RECHECKS.load(Acquire));
    assert_eq!(end.interruptions, 2);
    assert_eq!(phase.load(Acquire), 7);
    let report = end.last.unwrap();
    assert!(second_wait.contains(&report.pc));
    assert_eq!(report.cause, (1 << (usize::BITS - 1)) | 1);
    assert_eq!(
        (report.stack, report.tp, report.gp),
        (image.stack, 0x64, 0x71)
    );
    phase.store(8, Release);
    wait_for_older(9);
    let Err(lease) = lease.retire() else {
        panic!("retirement cannot discard the late original hint");
    };
    assert_eq!(lease.service_pending(), Ok(true));
    assert_eq!(lease.service_pending(), Ok(false));
    assert_eq!(lease.observe(), Some(end));
    assert_eq!(phase.load(Acquire), 10);
    let mut receiver = lease.retire().ok().unwrap();
    assert_eq!(receiver.pending(), Ok(false));
    unsafe { receiver.shut() }.unwrap();
    // Retiring software leaves the original timer appointment reachable.
    let completed = timed.observe().unwrap().completed;
    assert!(completed >= timer_capture.completed);
    assert_eq!(
        user::published_timer_count().load(Acquire),
        initial + completed
    );
    let timer = timed.retire().ok().unwrap().0;
    assert_eq!(timer.state(), State::Idle);
    assert_eq!(timer.pending(), Ok(false));
    leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        exited,
    )
    .unwrap();
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: 0x751 })
    );
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(super::Fast).unwrap() == CloseProgress::Retired));
    write(
        "PASS published User8004 receives Sstc and SBI in one occupancy, old hint stays an ordinary recheck\n",
    );
    timer
}
