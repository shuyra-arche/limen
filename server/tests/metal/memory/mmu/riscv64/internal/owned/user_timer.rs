//! A true published User8004 Unit interrupted under two real occupancies.

use core::{cell::UnsafeCell, mem::MaybeUninit, sync::atomic::Ordering::Acquire, time::Duration};

use guest::execution::Resident;
use metal::interrupt::treaty::AbsoluteTimer;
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
        chrono::treaty::Clock,
        description::treaty::devicetree::DeviceTree,
        interrupt::treaty::reception::supervisor::{Reception, Supervisor},
        processor::{
            description::riscv64::isa::RiscvIsa,
            treaty::{RiscvCpus, RuntimeTrap, UserTimerStorage},
        },
    },
    metal_riscv64::{
        chrono::{counter::Counter, description::RiscvTimebase},
        interrupt::timer::{State, Timer},
    },
};

use super::{shared::Peer, smp, user, window_timer::WindowTimer};

pub(super) struct Lines {
    pub(super) description: DeviceTree<'static>,
    pub(super) external: Option<Reception>,
    pub(super) timer: Timer<'static>,
    pub(super) clock: &'static Clock,
}

struct Slot(UnsafeCell<Option<Lines>>);
// Only the original started peer writes this once and later consumes it
// while actually running its original Kernel witness on the same hart.
unsafe impl Sync for Slot {}
static LINES: Slot = Slot(UnsafeCell::new(None));

pub(super) fn take_lines(current: &limen_server::cross::continuation::Current) -> Lines {
    assert_eq!(current.processor(), smp::peer());
    unsafe { (&mut *LINES.0.get()).take().unwrap() }
}

pub(super) fn with_timer_and_external(
    use_lines: impl FnOnce(
        Timer<'static>,
        Reception,
        &DeviceTree<'static>,
    ) -> (Timer<'static>, Reception),
) {
    // This is still the same ordinary peer, before its Kernel fixture
    // consumes the original lines. The User service does not access LINES.
    let owner = unsafe { &mut *LINES.0.get() };
    let mut lines = owner.take().unwrap();
    let (timer, line) = use_lines(
        lines.timer,
        lines.external.take().unwrap(),
        &lines.description,
    );
    lines.timer = timer;
    lines.external = Some(line);
    *owner = Some(lines);
}

pub(super) fn with_timer(use_timer: impl FnOnce(Timer<'static>) -> Timer<'static>) {
    let owner = unsafe { &mut *LINES.0.get() };
    let mut lines = owner.take().unwrap();
    lines.timer = use_timer(lines.timer);
    *owner = Some(lines);
}

#[inline(never)]
pub(super) fn check_and_supply(
    execution: &'static Resident,
    input: &Peer,
    trap: &'static RuntimeTrap,
) {
    let firmware = input.firmware();
    // The original DTB is retained by the installed shared root until
    // every source below is done. Only this once-started peer can get here.
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let description = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&description).unwrap().unwrap();
    let hart = smp::peer() as u64;
    let cpu = cpus.cpu(hart).unwrap();
    let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
    let timebase = RiscvTimebase::describe(&description).unwrap().unwrap();
    let lines = Supervisor::take().unwrap();
    static mut COUNTER: MaybeUninit<Counter<'static>> = MaybeUninit::uninit();
    static mut TIMER_LINE: MaybeUninit<Reception> = MaybeUninit::uninit();
    let counter = unsafe {
        (&mut *(&raw mut COUNTER))
            .write(Counter::admit::<guest::CounterRegister>(timebase, hart).unwrap())
    };
    let line = unsafe { (&mut *(&raw mut TIMER_LINE)).write(lines.timer) };
    let mut timer =
        unsafe { Timer::admit_sstc::<guest::SstcRegisters>(&cpu, isa, counter, line) }.unwrap();
    unsafe { timer.clear() }.unwrap();
    let clock = counter.clock();
    assert_eq!(clock.frequency().get(), 10_000_000);
    let timer = run(execution, input, trap, timer);
    let local = unsafe { &mut *LINES.0.get() };
    assert!(local.is_none());
    *local = Some(Lines {
        description,
        external: Some(lines.external),
        timer,
        clock,
    });
}

#[inline(never)]
fn run(
    execution: &'static Resident,
    input: &Peer,
    trap: &'static RuntimeTrap,
    timer: Timer<'static>,
) -> Timer<'static> {
    static STORAGE: UserTimerStorage<WindowTimer> = UserTimerStorage::EMPTY;
    static CAGE: CageStorage = CageStorage::new();
    let cage = CAGE.create().unwrap();
    let image = user::published_timer_image();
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

    let timer = WindowTimer(timer, user::tick);
    let timer = unsafe { trap.appoint_user_timer(&STORAGE, timer, Duration::ZERO) }
        .err()
        .expect("zero is not a real comparison interval");
    assert_eq!(timer.0.state(), State::Idle);
    let lease = unsafe { trap.appoint_user_timer(&STORAGE, timer, Duration::from_millis(15)) }
        .ok()
        .unwrap();
    assert_eq!(lease.observe().unwrap().completed, 0);

    assert_eq!(user::published_timer_count().load(Acquire), 0);
    let mut prior = None;
    let mut observed = lease.observe().unwrap();
    for (window, span) in user::published_timer_waits().into_iter().enumerate() {
        let occupied = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap_or_else(|| {
            panic!(
                "no ready User in timer window {window}, lifecycle {:?}, original observations {:?}",
                execution.units.lifecycle(unit),
                lease.observe()
            )
        });
        assert_eq!(occupied.unit(), unit);
        assert_eq!(occupied.processor(), smp::peer());
        let next = lease.observe().unwrap();
        assert!(next.completed > observed.completed);
        assert_eq!(user::published_timer_count().load(Acquire), next.completed);
        let (comparison, report) = next.last.unwrap();
        assert_eq!(report.cause, (1 << (usize::BITS - 1)) | 5);
        assert!(
            span.contains(&report.pc),
            "Sstc PC {:#x} outside User wait {span:#x?}",
            report.pc
        );
        assert_eq!(
            (report.stack, report.tp, report.gp),
            (image.stack, 0x4b, 0x5d)
        );
        if let Some((old, prior_comparison)) = prior {
            assert_ne!(occupied, old);
            assert!(comparison > prior_comparison);
            assert!(
                leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    old
                )
                .is_err()
            );
        }
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
        if window == 0 {
            // The first timed wait must yield a live Unit before it can
            // be dispatched for the second independent comparison.
            assert_eq!(
                execution.units.lifecycle(unit),
                Ok(Lifecycle::Living),
                "first timed User did not yield after {next:?}"
            );
        }
        prior = Some((occupied, comparison));
        observed = next;
    }
    let timer = lease.retire().ok().unwrap().0;
    assert_eq!(timer.state(), State::Idle);
    assert_eq!(timer.pending(), Ok(false));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: 0x74a })
    );
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(super::Fast).unwrap() == CloseProgress::Retired));
    write("PASS published User8004 receives Sstc in both exact Room occupancies and exits\n");
    timer
}
