//! Native observations around the ordinary Server path. No replacement
//! dispatcher or alternative launch protocol lives in this fixture.
use super::startup::Startup;
use crate::{
    basis::{
        nest::DeckPermit,
        pend::HoldingAccess,
        room::{AdmissionId, Admissions, Occupancy, Participants, Room},
        unit::{End, FirstAdmission, PublishedUnit, Stacks, UnitId, UnitPermit, UnitRecord},
    },
    cross::{
        admission,
        continuation::{Current, KernelBinding, UnitPool, ending},
        custody::internal::Binding,
        founding::create_with_context_permit,
        occupancy::entry,
        participation,
    },
    units::{
        dispatch::Dispatch,
        request::{FirstUser, StartupRoute},
    },
    utils::sync::treaty::TurnMode::Fast,
};
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use metal::{
    boot::treaty::write,
    processor::treaty::{Dispatchers, Major},
};

const USER_RETURN: u64 = 0x7872;
const WORK_RETURN: u64 = 0x7873;
pub struct Probe {
    pub loader: fn(&mut Current) -> u64,
    pub loaded: fn() -> crate::units::loader::Loaded,
    pub refund: fn(),
    pub check_context: fn(),
    pub stop: fn() -> !,
    pub stopped: fn() -> bool,
    pub time: fn() -> u64,
    pub ticks_per_second: u64,
    pub finish: fn() -> !,
    pub primary_stack: usize,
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

static MINOR_ATTACHED: AtomicUsize = AtomicUsize::new(0);
static REQUEST_PARKED: AtomicBool = AtomicBool::new(false);
static REQUEST_COMMITTED: AtomicBool = AtomicBool::new(false);

struct BootUnits {
    records: &'static crate::basis::pend::PendPool<UnitPermit>,
    routes: &'static crate::basis::pend::PendPool<crate::units::request::Grant>,
    cage: &'static crate::basis::cage::CageOwner,
    units: &'static UnitPool,
    room: &'static Room,
    kernel: UnitId,
    user: UnitId,
    work: UnitId,
    position: &'static FirstAdmission,
    submit_user: HoldingAccess<UnitPermit>,
    context_grant: HoldingAccess<DeckPermit>,
    binding: Binding,
    work_object: &'static PublishedUnit,
    second: Option<(UnitId, &'static PublishedUnit)>,
    first_user: &'static PublishedUnit,
    platform: &'static Probe,
}
static mut FIRST: MaybeUninit<BootUnits> = MaybeUninit::uninit();
static mut SPARE: Option<UnitId> = None;
static DONE: AtomicBool = AtomicBool::new(false);

type Material<const S: usize, const A: usize, const P: usize, const D: usize> = (
    Major,
    &'static mut Stacks<S>,
    &'static mut [UnitRecord<KernelBinding>],
    &'static mut Admissions<A>,
    &'static mut Participants<P>,
    &'static mut Dispatchers<Occupancy, D>,
);

pub(super) fn unqualified<const S: usize, const A: usize, const P: usize, const D: usize>(
    major: Major,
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
            crate::basis::unit::KernelProfile::Context,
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
    cage: &'static crate::basis::cage::CageOwner,
) {
    let [sample, second] = unsafe { WORK };
    let (work, work_object) = sample.unwrap();
    static mut REVERSED: MaybeUninit<StartupRoute> = MaybeUninit::uninit();
    static WRONG: FirstAdmission = FirstAdmission::new();
    let reversed = unsafe { (&mut *(&raw mut REVERSED)).write(startup.service.reversed()) };
    let processor = metal::processor::treaty::try_current_processor().unwrap();
    for invalid in [
        Startup {
            stop: startup.submit,
            ..startup
        },
        Startup {
            service: reversed,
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
            cage,
            units: dispatch.units,
            room: dispatch.room,
            kernel: startup.kernel.0,
            user: startup.user,
            position: startup.position,
            submit_user: startup.submit,
            context_grant,
            work,
            work_object,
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
    assert!(admission::submit(first.units, first.room, first.user).is_err());
    assert!(
        admission::submit_with_permit(first.units, first.room, first.submit_user, Fast).is_err()
    );
    let work = admission::submit(first.units, first.room, first.work).unwrap();
    // Force a recoverable failure while the original Submit grant is live.
    assert!(launch.submit(current, first.submit_user).is_err());
    assert!(first.position.decision().is_none());
    admission::withdraw_ready(first.units, first.room, first.work, work).unwrap();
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
        current.id() == first().work || first().second.is_some_and(|(id, _)| id == current.id())
    );
    WORK_RETURN
}

pub(super) fn sealed(d: Dispatch, replay: Result<(), participation::Error>) {
    let first = first();
    (first.platform.check_context)();
    assert_eq!(replay, Err(participation::Error::Gone));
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

pub(crate) fn idle(d: Dispatch, root: Option<&mut super::KernelRoot>) {
    let first = first();
    let stack = d.set.resident_stack_range().unwrap().start;
    if stack != first.platform.primary_stack {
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
    let original = root.unwrap();
    let predecessor = original.custody.id();
    unsafe { original.retire_user() };
    close_services(d, first);
    successor(d, first, predecessor);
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

pub(crate) fn after(d: Dispatch, unit: UnitId) {
    let first = first();
    let (units, room, set) = (d.units, d.room, d.set);
    assert_eq!(
        set.resident_stack_range().unwrap().start,
        first.platform.primary_stack
    );
    if unit == first.kernel {
        assert_eq!(units.reap(unit), Ok(End::Returned { value: 0 }));
        if first.platform.close {
            d.route.shut(Fast).unwrap();
            return;
        }
        let spare = unsafe {
            create_with_context_permit(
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
    } else if unit == first.work {
        assert_eq!(
            first.work_object.reap(units, Fast),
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
        cage::{CloseProgress, ObjectProgress},
        pend::{RecordCursor, RecordDiscovery},
    };
    first.cage.begin_close().unwrap();
    assert!((0..128).any(|_| first.cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    for route in core::iter::once(d.route).chain(d.additional.iter().map(|e| e.route)) {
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

#[inline(never)]
fn successor(d: Dispatch, first: &BootUnits, predecessor: crate::basis::nest::NestId) {
    use crate::basis::cage::{CageStorage, CloseProgress};
    use crate::cross::occupancy::leave;
    let run = |id, target: Option<&mut super::KernelRoot>| {
        admission::submit(d.units, d.room, id).unwrap();
        let occupancy = entry::enter_local(
            d.units,
            d.room,
            d.set,
            d.terminal,
            target.map(|t| &mut t.custody),
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupancy.unit(), id);
        leave::vacate(d.units, d.room, d.set, occupancy).unwrap();
        ending::finish_end(d.units, d.room, id).unwrap();
    };
    static HOME: CageStorage = CageStorage::new();
    let cage = HOME.create().unwrap();
    let free = first.records.free_records().unwrap();
    let loader = unsafe {
        create_with_context_permit(
            d.units,
            first.platform.loader,
            first.binding,
            first.context_grant,
            Some(cage.reference()),
        )
    }
    .unwrap();
    run(loader, None);
    assert_eq!(d.units.reap(loader), Ok(End::Returned { value: 0 }));
    cage.begin_close().unwrap();
    assert!((0..32).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let loaded = (first.platform.loaded)();
    assert_ne!(loaded.root.custody.id(), predecessor);
    assert_ne!(loaded.root.custody.id(), first.binding.context().nest());
    assert_ne!(loaded.id(), first.user);
    assert_eq!(first.records.free_records().unwrap() + 1, free);
    assert!(admission::submit_with_permit(d.units, d.room, loaded.stop(), Fast).is_err());
    run(loaded.id(), Some(loaded.root));
    assert_eq!(
        unsafe { loaded.retire(d.units) },
        End::Returned { value: 0x7874 }
    );
    assert_eq!(first.records.free_records().unwrap(), free);
    (first.platform.refund)();
    write(
        "PASS ordinary Loader exited before second User, private Nest, STOP and allocations retired\n",
    );
}
