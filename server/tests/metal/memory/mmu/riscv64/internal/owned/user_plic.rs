//! The real published User runner receives the original retained PLIC route.

use core::{
    arch::asm,
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicU32,
        Ordering::{AcqRel, Acquire, Release},
    },
    time::Duration,
};
use guest::execution::Resident;
use metal::model::{InternalAddress, PhysicalRange};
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
        description::treaty::devicetree::DeviceTree,
        interrupt::{
            treaty::reception::{Barrier, ipi::Receiver, supervisor::Reception},
            treaty::{ClaimConfirmation, ClaimId, RouteControl},
        },
        memory::{
            access::treaty::register::{RegisterMapping, RegisterWindow},
            mmu::internal::Peer as HartPeer,
        },
        processor::treaty::{
            PlicService, RiscvCpus, RuntimeTrap, UserDoorbell, UserIpiStorage, UserPlicResources,
            UserPlicStorage, UserTimerStorage,
        },
    },
    metal_riscv64::interrupt::{
        plic::{
            ContextSlot, Controller, Destination, Failure, Limits, Route, RouteSlot, Source,
            SourceSlot, State,
        },
        timer::{State as TimerState, Timer},
    },
};

use super::{shared::Peer, smp, user, window_timer::WindowTimer};

#[path = "../../../../../interrupt/riscv64/external/rtc.rs"]
mod rtc;

type Mapping = RegisterMapping<&'static HartPeer>;
static mut RTC: MaybeUninit<Mapping> = MaybeUninit::uninit();
static SOURCE: AtomicU32 = AtomicU32::new(0);
// Arm only after the preceding native capture, leaving half a fresh
// Sstc period on either side of the intended RTC delivery.
const TIMER_PERIOD: Duration = Duration::from_millis(96);
const RTC_DELAY_NS: u64 = (TIMER_PERIOD.as_nanos() / 2) as u64;
pub(super) static IPI_CAPTURED: AtomicBool = AtomicBool::new(false);
pub(super) static OLDER_HINT: AtomicBool = AtomicBool::new(false);

fn tick() {
    user::tick();
    // In the second occupancy software is retired. Only the first native
    // timer stop after User publishes its second wait may arm the RTC.
    if user::published_plic_ready()
        .compare_exchange(2, 3, AcqRel, Acquire)
        .is_ok()
    {
        arm();
    }
}

fn mailbox(event: UserDoorbell) {
    let enabled: usize;
    unsafe { asm!("csrr {}, sie", out(reg) enabled, options(nostack, nomem)) };
    assert_eq!(
        enabled, 0,
        "mailbox service after all three sources are masked"
    );
    match event {
        UserDoorbell::Interrupted => {
            assert!(!IPI_CAPTURED.swap(true, AcqRel));
            // Arm the independent device after the original software capture.
            // The same User occupancy is still live and waiting for RTC.
            arm();
        }
        UserDoorbell::BeforeEntry => assert!(!OLDER_HINT.swap(true, AcqRel)),
        UserDoorbell::OutsideUser => panic!("unexpected late mixed-window notification"),
    }
}

fn with_rtc<R>(f: impl FnOnce(&mut RegisterWindow<'_>) -> R) -> R {
    // Only this original local peer has the device grant. Each use ends
    // before the next, and callback authority never borrows the PLIC map.
    let map = unsafe { (&mut *(&raw mut RTC)).assume_init_mut() };
    f(&mut map.window())
}

fn arm() {
    with_rtc(|alarm| rtc::arm(alarm, RTC_DELAY_NS));
}

fn service(claim: ClaimId) -> Result<(), Failure> {
    if claim.source() != SOURCE.load(Acquire) {
        return Err(Failure::Scope);
    }
    with_rtc(rtc::clear);
    user::published_plic_phase().fetch_add(1, Release);
    Ok(())
}

fn confirm(claim: ClaimId) -> ClaimConfirmation {
    // This fixture uses the declared QEMU virt PLIC gateway: the scoped
    // ordered completion to the original enabled context is accepted.
    // Device drain and successive original deliveries are tested separately.
    unsafe { ClaimConfirmation::platform_accepted(claim) }
}

#[inline(never)]
pub(super) fn check(
    execution: &'static Resident,
    input: &Peer,
    trap: &'static RuntimeTrap,
    tree: &DeviceTree<'static>,
    mut line: Reception,
    timer: Timer<'static>,
    software: &mut Option<Receiver>,
) -> (Timer<'static>, Reception) {
    static STORAGE: UserPlicStorage<Controller<'static, 'static>> = UserPlicStorage::EMPTY;
    static TIMER: UserTimerStorage<WindowTimer> = UserTimerStorage::EMPTY;
    static SOFTWARE: UserIpiStorage = UserIpiStorage::EMPTY;
    static CAGE: CageStorage = CageStorage::new();
    static mut PLIC: MaybeUninit<Mapping> = MaybeUninit::uninit();
    static mut CONTEXTS: [ContextSlot; 1] = [ContextSlot::EMPTY];
    static mut SOURCES: [SourceSlot; 1] = [SourceSlot::EMPTY];
    static mut ROUTES: [RouteSlot; 1] = [RouteSlot::EMPTY];

    let rtc = tree
        .nodes()
        .find(|node| node.compatible(b"google,goldfish-rtc").unwrap())
        .unwrap();
    let source = Source::read(tree, rtc).unwrap();
    let controller = source.controller();
    let cpus = RiscvCpus::read(tree).unwrap().unwrap();
    let destination = Destination::read(tree, &cpus, controller, line.hart()).unwrap();
    let index = destination.number();
    let route = Route::connect(source, destination).unwrap();
    let retained = |range: PhysicalRange| unsafe {
        // The original shared installation and its runtime retain the exact
        // two static MMIO apertures until the original PLIC lease releases
        // its source. Shared root changes do not edit these leaves.
        RegisterMapping::admit(
            range,
            InternalAddress::new(range.start().get()),
            input.original,
        )
        .ok()
        .unwrap()
    };
    let registers = unsafe { (&mut *(&raw mut PLIC)).write(retained(controller.registers())) };
    unsafe { (&mut *(&raw mut RTC)).write(retained(rtc.register(0).unwrap())) };
    with_rtc(rtc::clear);
    SOURCE.store(source.number(), Release);
    let mut native = unsafe {
        Controller::admit(
            controller,
            Limits::new(7, 7).unwrap(),
            &mut *(&raw mut CONTEXTS),
            &mut *(&raw mut SOURCES),
            &mut *(&raw mut ROUTES),
        )
    }
    .unwrap();
    let mut binding = {
        let mut mapping = registers.window();
        let mut access = unsafe { native.access(&mut mapping, Barrier::native()) }.unwrap();
        unsafe { access.prepare(destination, 1) }.unwrap();
        // The first lease belongs to the routed User test until the RTC
        // has been cleared and the retained receiver has drained its claim.
        let mut original = unsafe { access.reserve(route, 3) }.unwrap();
        use super::routed::interrupt::Action;
        use limen_server::{
            units::communication::interrupt::Progress, utils::sync::treaty::TurnMode::Fast,
        };
        use metal::interrupt::treaty::{Completion, HardwareClaim};
        let (physical, _, number) = access
            .control(&mut original)
            .unwrap()
            .destination()
            .unwrap();
        super::routed::interrupt::check(execution, input, physical, number, |irq, action| {
            match action {
                Action::Attach(id) => irq
                    .attach(id, &access.control(&mut original).unwrap())
                    .unwrap(),
                Action::Enable(program) => {
                    let state =
                        unsafe { irq.drive(program, &mut access.control(&mut original).unwrap()) };
                    assert_eq!(state, Ok(Progress::Completed));
                    unsafe { access.open(index, &mut line) }.unwrap();
                    // Poll this retained receiver while ordinary User execution
                    // owns the hart. No asynchronous callback can steal it.
                    access.pause_reception(index, &mut line).unwrap();
                }
                Action::Notify(id) => {
                    with_rtc(|alarm| rtc::arm(alarm, 1_000_000));
                    for _ in 0..1_000_000 {
                        if let Some(claim) = access.claim(index, &line).unwrap() {
                            irq.receive(id, &claim, false, Fast).unwrap();
                            let ticket = claim.identity();
                            with_rtc(rtc::clear);
                            let mut claim = claim;
                            assert_eq!(
                                unsafe { claim.finish() },
                                Ok(Completion::AwaitingAcceptance)
                            );
                            assert_eq!(
                                HardwareClaim::confirm(&mut claim, confirm(ticket)),
                                Ok(Completion::Settled)
                            );
                            unsafe { irq.settled(id, ticket) }.unwrap();
                            return;
                        }
                    }
                    panic!("missing notification from retained RTC route");
                }
                Action::Recheck => {
                    with_rtc(|alarm| assert_eq!(unsafe { alarm.read_u32(0x18) }.unwrap() & 1, 0));
                    assert!(access.claim(index, &line).unwrap().is_none());
                }
                Action::Isolate(id) => {
                    let mut lease = access.control(&mut original).unwrap();
                    lease.mask().unwrap();
                    unsafe { irq.isolate(id, &mut lease) }.unwrap();
                }
            }
        });
        let mut binding = unsafe { access.reserve(route, 3) }.unwrap();
        unsafe {
            access.control(&mut binding).unwrap().publish().unwrap();
            access.resume_reception(index, &mut line).unwrap();
        }
        access.pause_reception(index, &mut line).unwrap();
        binding
    };
    let resources = UserPlicResources {
        controller: native,
        destination,
        local: line,
        mapping: registers,
        device: PlicService {
            service,
            confirmation: confirm,
        },
    };
    let lease = unsafe { trap.appoint_user_plic(&STORAGE, resources) }
        .ok()
        .unwrap();
    let initial = user::published_timer_count().load(Acquire);
    let timer = WindowTimer(timer, tick);
    let timed = unsafe { trap.appoint_user_timer(&TIMER, timer, TIMER_PERIOD) }
        .ok()
        .unwrap();
    assert_eq!(user::published_plic_ready().load(Acquire), 0);
    let phase = user::published_plic_phase();
    assert_eq!(phase.load(Acquire), 0);
    let cage = CAGE.create().unwrap();
    let image = user::published_plic_image();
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
    let mut ipi = Some(
        unsafe { trap.appoint_user_ipi(&SOFTWARE, software.take().unwrap(), mailbox) }
            .ok()
            .unwrap(),
    );

    let mut past = None;
    let mut timer_count = 0;
    for (ordinal, wait) in user::published_plic_waits().into_iter().enumerate() {
        let occupied = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        assert_eq!(occupied.processor(), smp::peer());
        assert_eq!(
            user::published_plic_ready().load(Acquire),
            if ordinal == 0 { 1 } else { 3 }
        );
        let seen = lease.observe().unwrap();
        assert_eq!(
            (seen.before_entry, seen.interruptions),
            (0, ordinal as u64 + 1)
        );
        let (claim, native) = seen.last.unwrap();
        assert_eq!(native.cause, (1 << (usize::BITS - 1)) | 9);
        assert!(wait.contains(&native.pc));
        assert_eq!(
            (native.stack, native.tp, native.gp),
            (image.stack, 0x54, 0x72)
        );
        assert_eq!(claim.controller(), controller.registers().start());
        assert_eq!(claim.context(), index as u64);
        assert_eq!(claim.source(), source.number());
        let timer_observation = timed.observe().unwrap();
        assert!(timer_observation.completed > timer_count);
        let (_, timer_report) = timer_observation.last.unwrap();
        assert_eq!(timer_report.cause, (1 << (usize::BITS - 1)) | 5);
        assert_eq!(
            (timer_report.stack, timer_report.tp, timer_report.gp),
            (image.stack, 0x54, 0x72)
        );
        timer_count = timer_observation.completed;
        assert_eq!(
            user::published_timer_count().load(Acquire),
            initial + timer_count
        );
        if let Some(first) = ipi.take() {
            let observed = first.observe().unwrap();
            assert_eq!(observed.interruptions, 1);
            let report = observed.last.unwrap();
            assert_eq!(report.cause, (1 << (usize::BITS - 1)) | 1);
            assert!(wait.contains(&report.pc));
            assert_eq!(
                (report.stack, report.tp, report.gp),
                (image.stack, 0x54, 0x72)
            );
            *software = Some(first.retire().ok().unwrap());
        }
        if let Some((prior, old_round)) = past {
            assert_ne!(prior, occupied);
            assert!(claim.round() > old_round);
            assert!(
                leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    prior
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
        past = Some((occupied, claim.round()));
    }

    // A genuine later RTC compares while the exact User has already left.
    // This old source must not be counted as a third User interrupt.
    let done = lease.observe();
    arm();
    smp::await_condition(
        || {
            let pending: usize;
            unsafe { asm!("csrr {}, sip", out(reg) pending, options(nostack, nomem)) };
            pending & (1 << 9) != 0
        },
        "late actual RTC PLIC hint outside User",
    );
    let Err(lease) = lease.retire() else {
        panic!("late original PLIC obligation cannot be discarded");
    };
    assert_eq!(lease.service_pending(), Ok(true));
    assert_eq!(lease.service_pending(), Ok(false));
    assert_eq!(lease.observe(), done);
    assert_eq!(phase.load(Acquire), 3);

    let mut returned = lease.retire().ok().unwrap();
    assert_eq!(timed.observe().unwrap().completed, timer_count);
    let timer = timed.retire().ok().unwrap().0;
    assert_eq!(timer.state(), TimerState::Idle);
    assert_eq!(timer.pending(), Ok(false));
    let mut mapping = returned.mapping.window();
    let mut access =
        unsafe { returned.controller.access(&mut mapping, Barrier::native()) }.unwrap();
    {
        let mut original = access.control(&mut binding).unwrap();
        original.mask().unwrap();
        unsafe { original.retire() }.unwrap();
    }
    unsafe { access.shut(index, &mut returned.local) }.unwrap();
    assert_eq!(access.state(index), Ok(State::Shut));
    access.detach(index).unwrap();
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: 0x781 })
    );
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(super::Fast).unwrap() == CloseProgress::Retired));
    write(
        "PASS published User8004 receives Sstc, SBI and RTC PLIC in one occupancy and drains the late exact route\n",
    );
    (timer, returned.local)
}
