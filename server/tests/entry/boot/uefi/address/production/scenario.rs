//! Shared startup and service chain for the two production UEFI guests.
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    },
};
use limen_treaty::{manifest, start};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectSlot},
            nest::DeckPermit,
            pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply},
            room::{Admissions, Occupancy, Participants, Room},
            unit::{
                End, PublishedUnit, Stacks, UnitCustody, UnitId, UnitPermit, UnitRecord, UnitRights,
            },
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, UnitPool, ending},
            custody::internal::Binding,
            founding::{create_first_user_local, create_with_context_permit},
            holding::unit::transfer_permit_to_cage,
            occupancy::{entry, leave},
            participation,
        },
        entry::boot::seal::{FirstUnits, Launch, Prepared, Runtime, Seal},
        units::{
            execution::ExecutionProvider,
            request::{Grant, ReceiptRights, RouteAccess, RouteSlot, RouteTarget},
        },
        utils::sync::treaty::TurnMode::Fast,
    },
    metal::{
        boot::treaty::write,
        processor::treaty::{
            DispatchSet, Dispatchers, Major, RuntimeEntry, Stack, Terminal, user::Image,
        },
    },
};

const PAGE: usize = 4096;
pub(super) const USER_RETURN: u64 = 0x7872;
pub(super) const CLOCK_DOMAIN: u64 = 1;
const KERNEL_RETURN: u64 = 0x7871;
const WORK_RETURN: u64 = 0x7873;

#[derive(Clone, Copy)]
pub(super) struct Platform {
    pub(super) check_context: fn(),
    pub(super) retire: fn(&Runtime),
    pub(super) start: fn(fn(usize, usize) -> !),
    pub(super) stop: fn() -> !,
    pub(super) stopped: fn() -> bool,
    pub(super) time: fn() -> u64,
    pub(super) ticks_per_second: u64,
}

pub(super) struct Funding {
    pub(super) routes: &'static PendPool<Grant>,
    pub(super) units: &'static PendPool<UnitPermit>,
}

static RELEASE_MINOR: AtomicBool = AtomicBool::new(false);
static MINOR_WAITING: AtomicBool = AtomicBool::new(false);
static MINOR_ATTACHED: AtomicBool = AtomicBool::new(false);
static REQUEST_PARKED: AtomicBool = AtomicBool::new(false);
static REQUEST_COMMITTED: AtomicBool = AtomicBool::new(false);
static MINOR_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(late_dispatch, ());

struct BootUnits {
    units: &'static UnitPool,
    room: &'static Room,
    kernel: UnitId,
    user: UnitId,
    work: UnitId,
    provider: &'static ExecutionProvider,
    route: &'static RouteAccess,
    position: &'static limen_server::basis::unit::FirstAdmission,
    submit_user: HoldingAccess<UnitPermit>,
    context_grant: HoldingAccess<DeckPermit>,
    work_object: PublishedUnit,
    first_user: PublishedUnit,
    _cages: [CageOwner; 5],
    platform: Platform,
}

static mut FIRST: MaybeUninit<BootUnits> = MaybeUninit::uninit();
use limen_server::units::request::{FirstUser, StartupRoute};
static mut K_WORK: Option<FirstUser> = None;
static mut RUNTIME: Option<&'static Runtime> = None;
static mut PREPARED: MaybeUninit<Prepared> = MaybeUninit::uninit();
#[inline(never)]
pub(super) fn enter(
    mut seal: Seal,
    major: Major,
    binding: Binding,
    grant: HoldingAccess<DeckPermit>,
    terminal: Terminal,
    image: Image,
    funding: Funding,
    platform: Platform,
    prepare_arguments: impl FnOnce(u64, start::RouteDescription),
) -> ! {
    static mut STACKS: Stacks<3> = Stacks::new();
    static mut K_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut U_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut WORK_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut UNITS: [UnitRecord<KernelBinding>; 3] = [const { UnitRecord::EMPTY }; 3];
    static mut ADMISSIONS: Admissions<2> = Admissions::new();
    static mut PARTICIPANTS: Participants<2> = Participants::new();
    static mut DISPATCH: Dispatchers<Occupancy, 2> = Dispatchers::new();
    static mut POOL: MaybeUninit<UnitPool> = MaybeUninit::uninit();
    static mut ROOM: MaybeUninit<Room> = MaybeUninit::uninit();
    static mut SET: MaybeUninit<DispatchSet<Occupancy>> = MaybeUninit::uninit();
    static mut ENTRY: MaybeUninit<RuntimeEntry<Runtime>> = MaybeUninit::uninit();
    static K_CAGE: CageStorage = CageStorage::new();
    static U_CAGE: CageStorage = CageStorage::new();
    static WORK_CAGE: CageStorage = CageStorage::new();
    static UNIT_CAGE: CageStorage = CageStorage::new();
    static ROUTE_CAGE: CageStorage = CageStorage::new();
    static ROUTE: RouteSlot = RouteSlot::new();
    static SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static FIRST_SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static FIRST_USER: ObjectSlot<UnitCustody> = ObjectSlot::new();
    static WORK: ObjectSlot<UnitCustody> = ObjectSlot::new();
    static mut PROVIDER: MaybeUninit<ExecutionProvider> = MaybeUninit::uninit();
    static mut ACCESS: MaybeUninit<RouteAccess> = MaybeUninit::uninit();

    let stacks = unsafe { &mut *(&raw mut STACKS) };
    stacks
        .supply(0, unsafe { &mut *(&raw mut K_STACK) })
        .ok()
        .unwrap();
    stacks
        .supply(1, unsafe { &mut *(&raw mut U_STACK) })
        .ok()
        .unwrap();
    stacks
        .supply(2, unsafe { &mut *(&raw mut WORK_STACK) })
        .ok()
        .unwrap();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCH) };
    unsafe { super::runtime::supply(dispatchers) };
    assert!(dispatchers.supply_minor(1, &super::MINOR));
    let (units, room, set) = seal
        .establish(
            major,
            binding,
            stacks,
            unsafe { &mut *(&raw mut UNITS) },
            unsafe { &mut *(&raw mut ADMISSIONS) },
            unsafe { &mut *(&raw mut PARTICIPANTS) },
            dispatchers,
        )
        .map_err(|failure| failure.reason)
        .unwrap();
    let units = unsafe { (&mut *(&raw mut POOL)).write(units) };
    let room = unsafe { (&mut *(&raw mut ROOM)).write(room) };
    let dispatchers = unsafe { (&mut *(&raw mut SET)).write(set) };
    let kernel_cage = K_CAGE.create().unwrap();
    let user_cage = U_CAGE.create().unwrap();
    let work_cage = WORK_CAGE.create().unwrap();
    let unit_issuer = UNIT_CAGE.create().unwrap();
    let route_issuer = ROUTE_CAGE.create().unwrap();
    let kernel = unsafe {
        create_with_context_permit(
            units,
            first_kernel,
            binding,
            grant,
            Some(kernel_cage.reference()),
        )
    }
    .unwrap();
    let work = unsafe {
        create_with_context_permit(
            units,
            work_entry,
            binding,
            grant,
            Some(work_cage.reference()),
        )
    }
    .unwrap();
    static mut POSITION: limen_server::basis::unit::FirstAdmission =
        limen_server::basis::unit::FirstAdmission::new();
    let (user, position) = unsafe {
        create_first_user_local(
            units,
            limen_server::entry::hook::user(image),
            binding,
            grant,
            user_cage.reference(),
            &mut *(&raw mut POSITION),
        )
    }
    .map_err(|failure| failure.0)
    .unwrap();
    assert!(admission::submit(units, room, user).is_err());
    assert!(position.decision().is_none());
    let kernel_admission = admission::submit(units, room, kernel).unwrap();
    let work_object = units
        .publish_in(work, unit_issuer.directory(), &WORK, Fast)
        .unwrap();
    let first_user = units
        .publish_in(user, unit_issuer.directory(), &FIRST_USER, Fast)
        .unwrap();
    let (submit_work, _) = work_object
        .issue_permit(
            units,
            UnitRights::SUBMIT,
            RootSupply::new(funding.units, &SUBMIT),
            Fast,
        )
        .unwrap();
    let (submit_user, _) = first_user
        .issue_permit(
            units,
            UnitRights::SUBMIT,
            RootSupply::new(funding.units, &FIRST_SUBMIT),
            Fast,
        )
        .unwrap();
    let consent = user_cage.reserve().unwrap();
    let work_handle =
        transfer_permit_to_cage(units, submit_work, &user_cage, consent, Fast).unwrap();
    user_cage.receipts().forget(consent).unwrap();
    let work_handle = user_cage.expose_handle(work_handle).unwrap().word();

    let provider =
        unsafe { (&mut *(&raw mut PROVIDER)).write(ExecutionProvider::new(units).unwrap()) };
    let consent = user_cage.reserve_initial(2).unwrap();
    let access = provider
        .routes()
        .open(
            &route_issuer,
            &ROUTE,
            funding.routes,
            RouteTarget {
                unit: user,
                cage: &user_cage,
                receive: consent,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let pair = user_cage
        .receipts()
        .initial_result(consent)
        .unwrap()
        .unwrap();
    user_cage.receipts().forget(consent).unwrap();
    let route = unsafe { (&mut *(&raw mut ACCESS)).write(access) };
    let role_handles = [pair.as_slice()[0], pair.as_slice()[1]];
    let target_cage = user_cage.reference();
    static mut SERVICE: MaybeUninit<StartupRoute> = MaybeUninit::uninit();
    let service: &'static StartupRoute = unsafe {
        (&mut *(&raw mut SERVICE)).write(provider.startup_route(route, target_cage, role_handles))
    };
    let description = start::RouteDescription {
        contract: 4097,
        major: 1,
        minor: 0,
        class: start::RouteClass::Business,
        identity: route.id().words(),
        route: user_cage.expose_handle(pair.as_slice()[0]).unwrap().word(),
        receipt: user_cage.expose_handle(pair.as_slice()[1]).unwrap().word(),
    };
    prepare_arguments(work_handle, description);
    // Neither of the successor's read-only U pages has a writable alias.
    unsafe {
        (&mut *(&raw mut FIRST)).write(BootUnits {
            units,
            room,
            kernel,
            user,
            work,
            provider,
            route,
            position,
            submit_user,
            context_grant: grant,
            work_object,
            first_user,
            _cages: [kernel_cage, user_cage, work_cage, unit_issuer, route_issuer],
            platform,
        });
    }
    let storage = unsafe { &mut *(&raw mut ENTRY) };
    let launch = |service| Launch {
        units,
        room,
        dispatchers,
        binding,
        first: FirstUnits {
            kernel: (kernel, kernel_admission),
            submit: submit_user,
            position,
            user,
        },
        service,
        terminal,
    };
    static mut REVERSED: MaybeUninit<StartupRoute> = MaybeUninit::uninit();
    let reversed = unsafe {
        (&mut *(&raw mut REVERSED)).write(provider.startup_route(
            route,
            target_cage,
            [role_handles[1], role_handles[0]],
        ))
    };
    let failure = seal
        .prepare(launch(reversed), schedule, storage)
        .err()
        .unwrap();
    assert_eq!(failure.reason, participation::Error::Protection);
    static WRONG: limen_server::basis::unit::FirstAdmission =
        limen_server::basis::unit::FirstAdmission::new();
    let mut unrelated = launch(service);
    unrelated.first.position = &WRONG;
    let failure = failure
        .seal
        .prepare(unrelated, schedule, failure.storage)
        .err()
        .unwrap();
    assert_eq!(failure.reason, participation::Error::Protection);
    assert!(WRONG.decision().is_none() && position.decision().is_none());
    let prepared = failure
        .seal
        .prepare(launch(service), schedule, failure.storage)
        .map_err(|failure| failure.reason)
        .unwrap();
    let prepared: &Prepared = unsafe { (&mut *(&raw mut PREPARED)).write(prepared) };
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    (first.platform.start)(late_minor);
    wait_until(|| MINOR_WAITING.load(Acquire));
    unsafe { prepared.enter() }.unwrap()
}

fn first_kernel(current: &mut Current) -> u64 {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(current.id(), first.kernel);
    (first.platform.check_context)();
    // The sole K consumes its own work, with no lookup of the Seal record.
    let launch = unsafe { (&mut *(&raw mut K_WORK)).take().unwrap() };
    assert!(admission::submit(first.units, first.room, first.user).is_err());
    assert!(
        admission::submit_with_permit(first.units, first.room, first.submit_user, Fast).is_err()
    );
    let work = admission::submit(first.units, first.room, first.work).unwrap();
    // Force a recoverable failure while the original Submit grant is live.
    assert!(launch.submit(current, first.submit_user).is_err());
    assert!(first.position.decision().is_none());
    admission::withdraw_ready(first.units, first.room, first.work, work).unwrap();
    let admission = launch.submit(current, first.submit_user).unwrap();
    admission::withdraw_ready(first.units, first.room, first.user, admission).unwrap();
    let next =
        admission::submit_with_permit(first.units, first.room, first.submit_user, Fast).unwrap();
    assert_ne!(next, admission);
    let committed = first.position.decision().unwrap();
    assert!(launch.submit(current, first.submit_user).is_err());
    assert_eq!(first.position.decision(), Some(committed));
    KERNEL_RETURN
}

pub(super) fn write_start(
    bytes: &mut [u8],
    image: Image,
    work: u64,
    route: start::RouteDescription,
) {
    bytes.fill(0);
    let manifest = manifest::EMPTY;
    bytes[PAGE as usize..PAGE as usize + manifest.len()].copy_from_slice(&manifest);
    let mut application = [0; 16];
    application[..8].copy_from_slice(&(image.arguments as u64 + PAGE as u64).to_le_bytes());
    application[8..].copy_from_slice(&(manifest.len() as u64).to_le_bytes());
    let descriptor = start::Description {
        clock_domain: CLOCK_DOMAIN,
        handles: &[work],
        routes: &[route],
        arguments: &application,
    };
    let mut handles = [0; 3];
    let mut identities = [[0; 2]; 1];
    let workspace = start::Workspace {
        handles: &mut handles,
        identities: &mut identities,
    };
    let len = descriptor
        .write(&mut bytes[16..PAGE as usize], workspace)
        .unwrap();
    assert_eq!(len, 160);
    bytes[..8].copy_from_slice(&((image.arguments + 16) as u64).to_le_bytes());
    bytes[8..16].copy_from_slice(&(len as u64).to_le_bytes());
}

fn work_entry(current: &mut Current) -> u64 {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(current.id(), first.work);
    WORK_RETURN
}

fn late_minor(_: usize, _: usize) -> ! {
    let prepared = unsafe { (&*(&raw const PREPARED)).assume_init_ref() };
    unsafe { prepared.enter_minor(&MINOR_RUNTIME) }.unwrap()
}

fn late_dispatch(_: &'static ()) -> ! {
    MINOR_WAITING.store(true, Release);
    wait_until(|| RELEASE_MINOR.load(Acquire));
    let runtime = unsafe { (&raw const RUNTIME).read() }.unwrap();
    let room = runtime.room();
    let dispatchers = runtime.dispatchers();
    assert_eq!(
        dispatchers.resident_stack_range().unwrap(),
        super::MINOR.stack_range()
    );
    participation::attach(room, dispatchers).unwrap();
    let occupancy = entry::enter(runtime.units(), room, dispatchers, runtime.terminal());
    // The original Ready K is fixed to the major's retained owned Context.
    assert_eq!(occupancy, Ok(None));
    let participant = room.local_participation(dispatchers).unwrap();
    MINOR_ATTACHED.store(true, Release);
    wait_until(|| REQUEST_PARKED.load(Acquire));

    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(
        first.provider.commit_call(first.route, room, dispatchers),
        Ok(true)
    );
    assert_eq!(room.begin_detach(participant), Ok(None));
    room.detach(dispatchers, participant).unwrap();
    // The original accepted effect and its decision both survive here.
    // The departing hart holds no Unit, Room slot or Turn at native stop.
    REQUEST_COMMITTED.store(true, Release);
    (first.platform.stop)()
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    let start = (first.platform.time)();
    while !ready() {
        assert!((first.platform.time)().wrapping_sub(start) < first.platform.ticks_per_second * 10);
        core::hint::spin_loop();
    }
}

fn schedule(runtime: &'static Runtime, work: FirstUser) -> ! {
    unsafe { (&raw mut K_WORK).write(Some(work)) };
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    (first.platform.check_context)();
    assert_eq!(
        runtime.dispatchers().resident_stack_range().unwrap().start,
        super::runtime::addresses()[1]
    );
    let prepared = unsafe { (&*(&raw const PREPARED)).assume_init_ref() };
    assert!(matches!(
        unsafe { prepared.enter() },
        Err(participation::Error::Gone)
    ));
    assert_eq!(
        runtime.room().local_participation(runtime.dispatchers()),
        Err(limen_server::basis::room::Error::Gone)
    );
    assert!(matches!(
        entry::enter(
            runtime.units(),
            runtime.room(),
            runtime.dispatchers(),
            runtime.terminal()
        ),
        Err(limen_server::cross::occupancy::Error::Unsupported)
    ));
    (first.platform.retire)(runtime);
    (first.platform.check_context)();
    unsafe {
        (&raw mut RUNTIME).write(Some(runtime));
    }
    RELEASE_MINOR.store(true, Release);
    wait_until(|| MINOR_ATTACHED.load(Acquire));
    participation::attach_in(runtime.room(), runtime.dispatchers(), runtime.binding()).unwrap();

    let (units, room, set) = (runtime.units(), runtime.room(), runtime.dispatchers());
    assert!(matches!(
        admission::submit(units, room, first.user),
        Err(admission::Error::Room(
            limen_server::basis::room::Error::State
        ))
    ));
    let dispatch = |unit| {
        let occupancy = entry::enter(units, room, set, runtime.terminal())
            .unwrap()
            .unwrap();
        assert_eq!(occupancy.unit(), unit);
        leave::vacate(units, room, set, occupancy).unwrap();
    };
    dispatch(first.kernel);
    ending::finish_end(units, room, first.kernel).unwrap();
    assert_eq!(
        units.reap(first.kernel),
        Ok(End::Returned {
            value: KERNEL_RETURN
        })
    );
    let spare = unsafe {
        create_with_context_permit(
            units,
            |_| unreachable!("inadmissible spare"),
            runtime.binding(),
            first.context_grant,
            None,
        )
    }
    .unwrap();
    dispatch(first.user);
    assert!(!(first.platform.stopped)());
    REQUEST_PARKED.store(true, Release);
    wait_until(|| REQUEST_COMMITTED.load(Acquire) && (first.platform.stopped)());
    assert_eq!(
        first.provider.commit_call(first.route, room, set),
        Ok(false)
    );
    assert_eq!(
        admission::submit(units, room, spare),
        Err(admission::Error::Capacity)
    );
    // Checkout of the result uses the original Park, even with both ordinary
    // admissions occupied by the blocked User and the queued work.
    assert_eq!(
        first.provider.routes().deliver_call(first.route, room, set),
        Ok(true)
    );
    assert_eq!(
        first.provider.routes().deliver_call(first.route, room, set),
        Ok(false)
    );
    ending::stop_dormant(units, room, spare).unwrap();
    ending::finish_end(units, room, spare).unwrap();
    assert_eq!(units.reap(spare), Ok(End::Cancelled));
    dispatch(first.work);
    ending::finish_end(units, room, first.work).unwrap();
    assert_eq!(
        first.work_object.reap(units, Fast),
        Ok(End::Returned { value: WORK_RETURN })
    );
    dispatch(first.user);
    ending::finish_end(units, room, first.user).unwrap();
    assert_eq!(
        first.first_user.reap(units, Fast),
        Ok(End::Returned { value: USER_RETURN })
    );
    assert_eq!(entry::enter(units, room, set, runtime.terminal()), Ok(None));
    assert!((first.platform.stopped)());
    #[cfg(target_arch = "aarch64")]
    write("PASS stop: PSCI reports the original Provider affinity OFF\n");
    #[cfg(target_arch = "x86_64")]
    write("PASS stop: NMI captured the original Provider after HLT with IF clear\n");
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
    guest::finish()
}
