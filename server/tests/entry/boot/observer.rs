//! Native observations around the ordinary Server path. No replacement
//! dispatcher or alternative launch protocol lives in this fixture.
use super::startup::Startup;
use crate::{
    basis::{
        mapping::DeckPermit,
        pend::HoldingAccess,
        room::{AdmissionId, Admissions, Occupancy, Participants, Room},
        unit::{End, FirstAdmission, PublishedUnit, Stacks, UnitId, UnitPermit, UnitRecord},
    },
    cross::{
        admission,
        continuation::{Current, KernelBinding, UnitPool, ending},
        custody::internal::Binding,
        founding::create_with_deck_permit,
        occupancy::entry,
        participation,
    },
    units::{dispatch::Dispatch, request::FirstUser},
    utils::sync::treaty::TurnMode::Fast,
};
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{AcqRel, Acquire, Release},
    },
};
use metal::{
    boot::treaty::write,
    processor::treaty::{Dispatchers, InitialEntry},
};

const USER_RETURN: u64 = 0x7872;
const WORK_RETURN: u64 = 0x7873;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopAt {
    Never,
    First,
    Submitted,
    Leaving,
    Vacated,
    AfterReserve,
    AfterPull,
    PairedDelivery,
}

impl StopAt {
    pub const fn delivery(self) -> bool {
        matches!(
            self,
            Self::AfterReserve | Self::AfterPull | Self::PairedDelivery
        )
    }
}

pub struct Probe {
    pub stop_at: StopAt,
    #[cfg(target_arch = "riscv64")]
    pub buffers: Option<(u64, u64)>,
    pub loader: fn(&mut Current) -> u64,
    pub refund: fn(&'static UnitPool),
    pub exercise: fn(&mut Current) -> u64,
    pub check_context: fn(),
    pub stop: fn() -> !,
    pub stopped: fn() -> bool,
    pub time: fn() -> u64,
    pub ticks_per_second: u64,
    pub finish: fn() -> !,
    pub primary_stack: usize,
    pub local_stack: fn() -> usize,
    pub peers: usize,
    pub peer_stack: Option<usize>,
    pub entry: usize,
    pub close: bool,
}
static mut PROBE: MaybeUninit<Probe> = MaybeUninit::uninit();

/// # Safety
/// Publish once before founding. The native start publishes both records.
pub unsafe fn observe(probe: Probe) {
    unsafe { (&mut *(&raw mut PROBE)).write(probe) };
}

static BOOT_TOP: AtomicUsize = AtomicUsize::new(0);

fn secondary() -> usize {
    // The native entry ABI exposes a transparent atomic word. Observe the
    // actual claim without changing it or borrowing the stack it describes.
    let word = core::ptr::from_ref(&metal::processor::entry::SECONDARY);
    unsafe { &*word.cast::<AtomicUsize>() }.load(Acquire)
}

pub fn record_boot_stack(stack: core::ops::Range<usize>) {
    assert_eq!(stack.len(), metal::processor::treaty::stack::BOOT);
    assert_eq!(secondary(), 0);
    assert_eq!(BOOT_TOP.swap(stack.end, AcqRel), 0);
}

static MINOR_ATTACHED: AtomicUsize = AtomicUsize::new(0);
static REQUEST_PARKED: AtomicBool = AtomicBool::new(false);
static REQUEST_COMMITTED: AtomicBool = AtomicBool::new(false);

struct BootUnits {
    records: &'static crate::basis::pend::PendPool<UnitPermit>,
    routes: &'static crate::basis::pend::PendPool<crate::units::request::Grant>,
    units: &'static UnitPool,
    room: &'static Room,
    kernel: UnitId,
    user: UnitId,
    work: Option<(UnitId, &'static PublishedUnit)>,
    position: &'static FirstAdmission,
    submit_user: HoldingAccess<UnitPermit>,
    stop_user: HoldingAccess<UnitPermit>,
    context_grant: HoldingAccess<DeckPermit>,
    binding: Binding,
    second: Option<(UnitId, &'static PublishedUnit)>,
    first_user: &'static PublishedUnit,
    platform: &'static Probe,
}
static mut FIRST: MaybeUninit<BootUnits> = MaybeUninit::uninit();
static mut SPARE: Option<UnitId> = None;
static DONE: AtomicBool = AtomicBool::new(false);

type Material<const S: usize, const A: usize, const P: usize, const D: usize> = (
    InitialEntry,
    &'static mut Stacks<S>,
    &'static mut [UnitRecord<KernelBinding>],
    &'static mut Admissions<A>,
    &'static mut Participants<P>,
    &'static mut Dispatchers<Occupancy, D>,
);

pub(super) fn unqualified<const S: usize, const A: usize, const P: usize, const D: usize>(
    major: InitialEntry,
    stacks: &'static mut Stacks<S>,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<A>,
    participants: &'static mut Participants<P>,
    dispatchers: &'static mut Dispatchers<Occupancy, D>,
) -> Material<S, A, P, D> {
    #[cfg(target_arch = "riscv64")]
    {
        use participation::establishment::{EstablishError, establish_with_stacks};
        let f = establish_with_stacks(
            major,
            crate::basis::unit::KernelProfile::Deck,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
        )
        .err()
        .unwrap();
        assert_eq!(f.reason, EstablishError::Unsupported);
        (
            f.major,
            f.stacks,
            f.records,
            f.admissions,
            f.participants,
            f.dispatchers,
        )
    }
    #[cfg(not(target_arch = "riscv64"))]
    (
        major,
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    )
}

// Written by the Major before publication and consumed once by inspect.
static mut WORK: [Option<(UnitId, &'static PublishedUnit)>; 2] = [None; 2];
pub(super) fn record_work(id: UnitId, object: &'static PublishedUnit) {
    let slots = unsafe { &mut *(&raw mut WORK) };
    *slots.iter_mut().find(|slot| slot.is_none()).unwrap() = Some((id, object));
}

pub(super) fn inspect(
    startup: Startup,
    dispatch: Dispatch,
    context_grant: HoldingAccess<DeckPermit>,
    first_user: &'static PublishedUnit,
    records: &'static crate::basis::pend::PendPool<UnitPermit>,
    routes: &'static crate::basis::pend::PendPool<crate::units::request::Grant>,
) {
    assert_eq!(secondary(), 0);
    let [work, second] = unsafe { WORK };
    static WRONG: FirstAdmission = FirstAdmission::new();
    let processor = metal::processor::treaty::try_current_processor().unwrap();
    for invalid in [
        Startup {
            stop: startup.submit,
            ..startup
        },
        Startup {
            service: startup.service.reversed(),
            ..startup
        },
        Startup {
            position: &WRONG,
            ..startup
        },
    ] {
        assert_eq!(
            invalid.prepare(processor),
            Err(participation::Error::Protection)
        );
    }
    assert!(WRONG.decision().is_none() && startup.position.decision().is_none());
    unsafe {
        (&mut *(&raw mut FIRST)).write(BootUnits {
            records,
            routes,
            units: dispatch.units,
            room: dispatch.room,
            kernel: startup.kernel.0,
            user: startup.user,
            position: startup.position,
            submit_user: startup.submit,
            stop_user: startup.stop,
            context_grant,
            work,
            second,
            first_user,
            binding: startup.binding,
            platform: (&*(&raw const PROBE)).assume_init_ref(),
        });
    }
}
fn first() -> &'static BootUnits {
    unsafe { (&*(&raw const FIRST)).assume_init_ref() }
}

pub(crate) fn before_submit(current: &Current, launch: FirstUser) {
    let first = first();
    assert_eq!(current.id(), first.kernel);
    (first.platform.check_context)();
    #[cfg(target_arch = "riscv64")]
    if let Some((input, output)) = first.platform.buffers {
        assert!(current.read_user_words(input, &mut [0; 8]).is_err());
        assert!(current.prepare_user_output(output, 8).is_err());
    }
    assert!(admission::submit(first.units, first.room, first.user).is_err());
    assert!(
        admission::submit_with_permit(first.units, first.room, first.submit_user, Fast).is_err()
    );
    let Some((id, _)) = first.work else {
        assert!(first.platform.stop_at.delivery());
        return;
    };
    let work = admission::submit(first.units, first.room, id).unwrap();
    // Force a recoverable failure while the original Submit grant is live.
    assert!(launch.submit(current, first.submit_user).is_err());
    assert!(first.position.decision().is_none());
    admission::withdraw_ready(first.units, first.room, id, work).unwrap();
}
pub(crate) fn after_submit(current: &Current, launch: FirstUser, admission: AdmissionId) {
    let first = first();
    admission::withdraw_ready(first.units, first.room, first.user, admission).unwrap();
    let next =
        admission::submit_with_permit(first.units, first.room, first.submit_user, Fast).unwrap();
    assert_ne!(next, admission);
    let committed = first.position.decision().unwrap();
    assert!(launch.submit(current, first.submit_user).is_err());
    assert_eq!(first.position.decision(), Some(committed));
}
pub fn work_entry(current: &mut Current) -> u64 {
    assert!(
        first().work.is_some_and(|(id, _)| id == current.id())
            || first().second.is_some_and(|(id, _)| id == current.id())
    );
    WORK_RETURN
}

pub(super) fn sealed(d: Dispatch, replay: Result<(), participation::Error>) {
    let first = first();
    (first.platform.check_context)();
    assert_eq!(replay, Err(participation::Error::Gone));
    assert!(!d.set.on_mapped_minor());
    let top = BOOT_TOP.load(Acquire);
    assert_ne!(top, 0);
    assert_eq!(secondary(), top);
    assert_eq!(
        d.set.resident_stack_range().unwrap().start,
        first.platform.primary_stack
    );
    assert_eq!(
        d.room.local_participation(d.set),
        Err(crate::basis::room::Error::Gone)
    );
    assert!(matches!(
        entry::enter(d.units, d.room, d.set, d.terminal),
        Err(crate::cross::occupancy::Error::Unsupported)
    ));
}

pub(super) fn wait_peer() {
    (first().platform.check_context)();
    wait_until(|| MINOR_ATTACHED.load(Acquire) == first().platform.peers);
}
pub(super) fn attached() {
    let first = first();
    assert!(matches!(
        admission::submit(first.units, first.room, first.user),
        Err(admission::Error::Room(crate::basis::room::Error::State))
    ));
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    let start = (first.platform.time)();
    while !ready() {
        assert!((first.platform.time)().wrapping_sub(start) < first.platform.ticks_per_second * 10);
        core::hint::spin_loop();
    }
}

pub(crate) fn idle(d: Dispatch) {
    let first = first();
    // Compare every processor, including the extra peers in the four-hart
    // image, with the slot selected by the original machine layout.
    let resident = d.set.resident_stack_range().unwrap();
    assert_eq!(resident.len(), metal::processor::treaty::stack::DISPATCHER);
    let stack = resident.start;
    assert_eq!(stack, (first.platform.local_stack)());
    assert_eq!(secondary(), BOOT_TOP.load(Acquire));
    let peer = stack != first.platform.primary_stack;
    assert_eq!(
        d.set.on_mapped_minor(),
        cfg!(target_arch = "riscv64") && peer
    );
    if peer {
        let participant = d.room.local_participation(d.set).unwrap();
        MINOR_ATTACHED.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
        if Some(stack) != first.platform.peer_stack {
            assert_eq!(d.room.begin_detach(participant), Ok(None));
            d.room.detach(d.set, participant).unwrap();
            (first.platform.stop)()
        }
        wait_until(|| REQUEST_PARKED.load(Acquire));
        if !first.platform.close {
            assert_eq!(d.provider.commit_call(d.route, d.room, d.set), Ok(true));
        }
        assert_eq!(d.room.begin_detach(participant), Ok(None));
        d.room.detach(d.set, participant).unwrap();
        REQUEST_COMMITTED.store(true, Release);
        (first.platform.stop)()
    }
    assert!(DONE.load(Acquire));
    if first.platform.stop_at.delivery() {
        if first.platform.stop_at == StopAt::PairedDelivery {
            assert!(FINISHED.load(Acquire));
            assert!(d.additional[0].peer.is_some());
        }
        close_services(d, first);
        (first.platform.check_context)();
        (first.platform.finish)()
    }
    if !STARTED.swap(true, core::sync::atomic::Ordering::AcqRel) {
        successor(d, first);
        return;
    }
    assert!(FINISHED.load(Acquire));
    let probe = unsafe { (&mut *(&raw mut STACK_PROBE)).take().unwrap() };
    assert_eq!(first.units.reap(probe), Ok(End::Returned { value: 0x7875 }));
    close_services(d, first);
    (first.platform.check_context)();

    if first.platform.peers == 0 {
        write("PASS one processor: Seal, User, local Provider and ordinary Work returned\n");
        (first.platform.finish)()
    }
    assert!((first.platform.stopped)());
    #[cfg(target_arch = "riscv64")]
    write(
        "PASS Provider: original hart stopped after commit, survivor recovered the original return at saturation\n",
    );
    #[cfg(target_arch = "aarch64")]
    write("PASS stop: PSCI reports the original Provider affinity OFF\n");
    #[cfg(target_arch = "x86_64")]
    write("PASS stop: NMI captured the original Provider after HLT with IF clear\n");
    #[cfg(not(target_arch = "riscv64"))]
    write(
        "PASS Provider: original processor stopped after commit, survivor recovered the original return at saturation\n",
    );
    write(
        "PASS Seal: permanent stack, original K Ready, normal Attach and K-to-U dispatch, repeated Seal refused\n",
    );
    write(
        "PASS first User: readonly Start and Manifest, authenticated Route, Provider returns original committed Submit\n",
    );
    write(
        "PASS startup: late Minor cannot take original K, saturated Provider recovery and scoped stack departure\n",
    );

    (first.platform.finish)()
}

pub(crate) fn after(d: Dispatch, unit: UnitId, ended: bool) {
    if DONE.load(Acquire) {
        // The dispatcher has already observed a nonterminal Leave. There
        // will be no further occupancy for this exact generation.
        if first().platform.stop_at == StopAt::Vacated && second(unit) {
            assert_eq!(
                d.units.lifecycle(unit),
                Ok(crate::basis::unit::Lifecycle::Living)
            );
            stop_second(d, unit);
        }
        return;
    }
    let first = first();
    let (units, room, set) = (d.units, d.room, d.set);
    assert_eq!(
        set.resident_stack_range().unwrap().start,
        first.platform.primary_stack
    );
    let Some((work, work_object)) = first.work else {
        assert!(first.platform.stop_at.delivery());
        assert_eq!(first.platform.peers, 0);
        if first.platform.stop_at == StopAt::PairedDelivery && second(unit) {
            return;
        }
        if unit == first.kernel {
            assert_eq!(units.reap(unit), Ok(End::Returned { value: 0 }));
        } else {
            assert_eq!(unit, first.user);
            if ended {
                assert_eq!(
                    first.first_user.reap(units, Fast),
                    Ok(End::Returned { value: USER_RETURN })
                );
                DONE.store(true, Release);
            }
        }
        return;
    };
    if unit == first.kernel {
        assert_eq!(units.reap(unit), Ok(End::Returned { value: 0 }));
        if first.platform.stop_at == StopAt::First {
            // This cancelled User will never submit the prepaid Work.
            ending::stop_dormant(units, room, work).unwrap();
            ending::finish_end(units, room, work).unwrap();
            assert_eq!(work_object.reap(units, Fast), Ok(End::Cancelled));
            let stack = units
                .state
                .acquire(|u| u.stack_range(first.user))
                .unwrap()
                .unwrap();
            stop(units, room, first.stop_user);
            // An independent finisher won. The original dispatcher must
            // still discover Ended and withdraw its own paused root.
            ending::finish_end(units, room, first.user).unwrap();
            units.state.acquire(|u| u.assert_returned(stack)).unwrap();
            return;
        }
        if first.platform.close {
            d.route.shut(Fast).unwrap();
            return;
        }
        let spare = unsafe {
            create_with_deck_permit(
                units,
                |_| unreachable!("inadmissible spare"),
                first.binding,
                first.context_grant,
                None,
            )
        }
        .unwrap();

        unsafe { (&raw mut SPARE).write(Some(spare)) };
    } else if let Some((_, second)) = first.second.filter(|(id, _)| *id == unit) {
        assert_eq!(
            second.reap(units, Fast),
            Ok(End::Returned { value: WORK_RETURN })
        );
        write("PASS second execution route delivered a distinct Work and result\n");
    } else if unit == work {
        assert_eq!(
            work_object.reap(units, Fast),
            Ok(End::Returned { value: WORK_RETURN })
        );
    } else {
        assert_eq!(unit, first.user);
        if REQUEST_PARKED.load(Acquire) {
            static NEXT: AtomicBool = AtomicBool::new(false);
            if first.second.is_some() && !NEXT.swap(true, core::sync::atomic::Ordering::AcqRel) {
                assert_eq!(d.additional.len(), 1);
                return;
            }
            assert_eq!(
                first.first_user.reap(units, Fast),
                Ok(End::Returned { value: USER_RETURN })
            );
            DONE.store(true, Release);
            return;
        }
        REQUEST_PARKED.store(true, Release);
        if first.platform.peers == 0 {
            if !first.platform.close {
                assert_eq!(d.provider.commit_call(d.route, room, set), Ok(true));
            }
        } else {
            wait_until(|| REQUEST_COMMITTED.load(Acquire) && (first.platform.stopped)());
        }
        if first.platform.close {
            let Ok(End::Faulted(fault)) = first.first_user.reap(units, Fast) else {
                panic!("closed service reached User")
            };
            assert_eq!(
                fault.instruction.unwrap().get(),
                first.platform.entry as u64
            );
            write("PASS first Enter refused after service closure, Ready withdrawal and K exit\n");
            (first.platform.finish)()
        }
        let spare = unsafe { (&mut *(&raw mut SPARE)).take().unwrap() };
        assert_eq!(d.provider.commit_call(d.route, room, set), Ok(false));
        assert_eq!(
            admission::submit(units, room, spare),
            Err(admission::Error::Capacity)
        );
        // Checkout of the result uses the original Park, even with both ordinary
        // admissions occupied by the blocked User and the queued work.
        assert_eq!(d.provider.service_call(d.route, room, set), Ok(true));
        assert_eq!(
            d.provider.routes().deliver_call(d.route, room, set),
            Ok(false)
        );
        ending::stop_dormant(units, room, spare).unwrap();
        ending::finish_end(units, room, spare).unwrap();
        assert_eq!(units.reap(spare), Ok(End::Cancelled));
    }
}

pub fn records() -> &'static crate::basis::pend::PendPool<UnitPermit> {
    first().records
}

#[inline(never)]
fn close_services(d: Dispatch, first: &BootUnits) {
    use crate::basis::{
        cage::{Error as CageError, ObjectProgress},
        pend::{RecordCursor, RecordDiscovery},
    };
    // Close belongs to the real dispatcher, including the Handle releases.
    assert_eq!(
        d.first_cage.reference().advance_receive_retirement(),
        Err(CageError::Gone)
    );
    for route in core::iter::once(d.route).chain(
        d.additional
            .iter()
            .flat_map(|e| core::iter::once(e.route).chain(e.peer)),
    ) {
        route.shut(Fast).unwrap();
        route.revoke(Fast).unwrap();
        assert!((0..32).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        let mut count = 0;
        loop {
            match route.discover_root(first.routes, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(root) => {
                    root.reclaim(Fast).unwrap();
                    count += 1;
                }
                RecordDiscovery::More => (),
                RecordDiscovery::End => break,
            }
        }
        assert_eq!(count, 2);
        route.retire(Fast).unwrap();
    }
    write("PASS first User Nest retired, Route and Receipt records recovered\n");
}

static STARTED: AtomicBool = AtomicBool::new(false);
static mut STACK_PROBE: Option<UnitId> = None;
static FINISHED: AtomicBool = AtomicBool::new(false);
static mut PREDECESSOR: Option<crate::basis::mapping::NestId> = None;
static mut LOADER: Option<(UnitId, crate::basis::cage::CageOwner, usize)> = None;
static mut SECOND: Option<(UnitId, usize)> = None;
pub(crate) fn original(id: crate::basis::mapping::NestId) {
    if first().platform.stop_at == StopAt::First {
        let first = first();
        assert_eq!(first.first_user.reap(first.units, Fast), Ok(End::Cancelled));
        assert!(!DONE.swap(true, core::sync::atomic::Ordering::AcqRel));
        write("PASS first User STOP observed after independent Ended without Enter\n");
    }
    assert!(unsafe { (&mut *(&raw mut PREDECESSOR)).replace(id) }.is_none());
}

#[inline(never)]
fn successor(d: Dispatch, first: &BootUnits) {
    use crate::basis::cage::CageStorage;
    static HOME: CageStorage = CageStorage::new();
    let cage = HOME.create().unwrap();
    let free = first.records.free_records().unwrap();
    let loader = unsafe {
        create_with_deck_permit(
            d.units,
            first.platform.loader,
            first.binding,
            first.context_grant,
            Some(cage.reference()),
        )
    }
    .unwrap();
    unsafe { (&raw mut LOADER).write(Some((loader, cage, free))) };
    admission::submit(d.units, d.room, loader).unwrap();
}
pub(crate) fn delivered(d: Dispatch, loaded: &crate::units::loader::Loaded) {
    use crate::basis::cage::CloseProgress;
    let first = first();
    let predecessor = unsafe { (&mut *(&raw mut PREDECESSOR)).take().unwrap() };
    let (loader, cage, free) = unsafe { (&mut *(&raw mut LOADER)).take().unwrap() };
    assert_eq!(d.units.reap(loader), Ok(End::Returned { value: 0 }));
    cage.begin_close().unwrap();
    assert!((0..32).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    assert_ne!(loaded.root.custody.id(), predecessor);
    assert_ne!(loaded.root.custody.id(), first.binding.deck().nest());
    assert_ne!(loaded.id(), first.user);
    assert_eq!(first.records.free_records().unwrap() + 1, free);
    assert!(admission::submit_with_permit(d.units, d.room, loaded.stop(), Fast).is_err());
    unsafe { (&raw mut SECOND).write(Some((loaded.id(), free))) };
}
// Only the original local dispatcher reads this once the peers have
// stopped. Keep the exact generation and stack through a denied finish.
static mut CONTROL: Option<(UnitId, HoldingAccess<UnitPermit>, core::ops::Range<usize>)> = None;

fn stop(units: &UnitPool, room: &Room, permit: HoldingAccess<UnitPermit>) {
    use crate::cross::occupancy::stop::{Stop, stop_with_permit};
    assert_eq!(
        stop_with_permit(units, room, permit, Fast),
        Ok(Stop::Selected)
    );
    assert_eq!(
        stop_with_permit(units, room, permit, Fast),
        Ok(Stop::Ending)
    );
}

pub(crate) fn submitted(item: &crate::units::loader::Loaded, units: &UnitPool, room: &Room) {
    let id = item.id();
    if first().platform.stop_at == StopAt::PairedDelivery {
        assert_ne!(id, first().user);
        assert_ne!(item.nest(), first().binding.deck().nest());
        let free = first().records.free_records().unwrap() + 1;
        assert!(unsafe { (&mut *(&raw mut SECOND)).replace((id, free)).is_none() });
    }
    let range = units.state.acquire(|u| u.stack_range(id)).unwrap().unwrap();
    assert!(unsafe { (&mut *(&raw mut CONTROL)).replace((id, item.stop(), range)) }.is_none());
    if first().platform.stop_at == StopAt::Submitted {
        stop(units, room, item.stop());
    }
}
fn second(unit: UnitId) -> bool {
    unsafe {
        (&*(&raw const CONTROL))
            .as_ref()
            .is_some_and(|p| p.0 == unit)
    }
}
fn stop_second(d: Dispatch, unit: UnitId) {
    let (id, permit, stack) = unsafe { (&*(&raw const CONTROL)).as_ref().unwrap() };
    assert_eq!(*id, unit);
    stop(d.units, d.room, *permit);
    assert_eq!(
        d.units
            .state
            .acquire(|u| u.stack_range(unit))
            .unwrap()
            .as_ref(),
        Ok(stack)
    );
}
pub(crate) fn leaving(d: Dispatch, unit: UnitId, returned: &mut Option<UnitId>) {
    if !DONE.load(Acquire) || !second(unit) {
        return;
    }
    assert_ne!(first().platform.stop_at, StopAt::Submitted);
    if first().platform.stop_at == StopAt::Leaving {
        stop_second(d, unit);
        // The actual Room receipt is still outstanding. Use the same
        // dispatcher position that will be retried after vacate.
        assert_eq!(d.finish_return(returned), None);
        assert_eq!(*returned, Some(unit));
        assert_eq!(
            d.units.lifecycle(unit),
            Ok(crate::basis::unit::Lifecycle::Ending)
        );
        assert!(
            d.units
                .state
                .acquire(|u| u.stack_range(unit))
                .unwrap()
                .is_ok()
        );
    }
}

pub(crate) fn retired(id: UnitId, end: End) {
    let first = first();
    let (expected, free) = unsafe { (&mut *(&raw mut SECOND)).take().unwrap() };
    assert_eq!(id, expected);
    let (original, _, stack) = unsafe { (&mut *(&raw mut CONTROL)).take().unwrap() };
    assert_eq!(id, original);
    match first.platform.stop_at {
        StopAt::AfterReserve | StopAt::AfterPull => unreachable!(),
        StopAt::Never | StopAt::First | StopAt::PairedDelivery => {
            assert_eq!(end, End::Returned { value: 0x7874 })
        }
        StopAt::Leaving | StopAt::Submitted | StopAt::Vacated => {
            assert_eq!(end, End::Cancelled);
            write("PASS stopped Loader product retired without a further Leave\n");
        }
    }
    assert_eq!(
        first.units.lifecycle(id),
        Err(crate::basis::unit::Error::Gone)
    );
    assert!(!FINISHED.swap(true, core::sync::atomic::Ordering::AcqRel));
    assert_eq!(first.records.free_records().unwrap(), free);
    first
        .units
        .state
        .acquire(|u| u.assert_returned(stack))
        .unwrap();
    if first.platform.stop_at == StopAt::PairedDelivery {
        write(
            "PASS paired User returned through ordinary Loader, STOP, stack and private Nest retired\n",
        );
        return;
    }
    (first.platform.refund)(first.units);
    let work = unsafe {
        create_with_deck_permit(
            first.units,
            first.platform.exercise,
            first.binding,
            first.context_grant,
            None,
        )
    }
    .unwrap();
    unsafe { (&raw mut STACK_PROBE).write(Some(work)) };
    admission::submit(first.units, first.room, work).unwrap();
    write(
        "PASS ordinary Loader exited before second User, private Nest, STOP and allocations retired\n",
    );
}
