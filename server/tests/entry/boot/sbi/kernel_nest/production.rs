//! Boot supplies real Units. The permanent dispatcher runs K and then U.

use super::{Context, PAGE, private_stack, tables};
use core::{
    arch::global_asm,
    mem::MaybeUninit,
    ptr, slice,
    sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    },
};
use guest::LocalStorage;
use limen_server::basis::unit::KernelProfile;
use limen_treaty::{manifest, start};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectSlot},
            nest::DeckPermit,
            pend::{HoldingAccess, HoldingSlot, Pend, PendPool, RootSupply},
            room::{Admissions, Occupancy, Participants, Room},
            unit::{
                End, PublishedUnit, Stacks, UnitCustody, UnitId, UnitPermit, UnitRecord, UnitRights,
            },
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, UnitPool, ending},
            founding::{create_first_user_local, create_with_context_permit},
            holding::unit::transfer_permit_to_cage,
            occupancy::{entry, leave},
            participation::{
                self,
                establishment::{EstablishError, establish_with_stacks},
            },
        },
        entry::{
            boot::seal::{FirstUnits, Launch, Prepared, Runtime, Seal},
            hook,
        },
        units::{
            execution::ExecutionProvider,
            request::{Grant, ReceiptRights, RouteAccess, RouteSlot, RouteTarget},
        },
        utils::{
            allocator::treaty::{
                Allowance,
                pool::{GroupReceipt, GroupSlot, Pool, Stable},
            },
            sync::treaty::{Supply, TurnMode::Fast},
        },
    },
    metal::{
        boot::treaty::write,
        firmware::treaty::sbi::HartService,
        memory::mmu::treaty::LeafAccess,
        processor::treaty::{
            DispatchSet, Dispatchers, Major, Minor, RuntimeEntry, RuntimeTrap, Sources, Stack,
            Startup, Terminal, user::Image,
        },
    },
    metal_riscv64::chrono::{counter::Counter, description::RiscvTimebase},
};

const USER_TEXT: usize = 0x4000_0000;
const USER_STACK: usize = USER_TEXT + 2 * PAGE as usize;
const USER_DATA: usize = USER_TEXT + 3 * PAGE as usize;
const USER_MANIFEST: usize = USER_DATA + PAGE as usize;
const USER_RETURN: u64 = 0x7872;
const KERNEL_RETURN: u64 = 0x7871;
const WORK_RETURN: u64 = 0x7873;
const ROUTE_RAM: u64 = private_stack::window_end();
const UNIT_RAM: u64 = ROUTE_RAM + 2 * PAGE;
const CLOCK_DOMAIN: u64 = 1;

pub(super) const fn window_end() -> u64 {
    UNIT_RAM + 2 * PAGE
}

type Records<P> = Pool<'static, Stable<Pend<P>>>;
type RecordGroup<P> = GroupSlot<'static, Stable<Pend<P>>>;

pub(super) struct Funding {
    early_stack: metal::model::PhysicalRange,
    routes: &'static PendPool<Grant>,
    units: &'static PendPool<UnitPermit>,
    _allowances: [Allowance; 2],
    _receipts: [GroupReceipt; 2],
    clock: Counter<'static>,
    pub(super) minor: (usize, HartService),
}

pub(super) fn fund(boot: &guest::Boot<'_>) -> Funding {
    static mut ROUTES: [RecordGroup<Grant>; 1] = [GroupSlot::EMPTY];
    static mut UNITS: [RecordGroup<UnitPermit>; 1] = [GroupSlot::EMPTY];
    static mut ROUTE_POOL: MaybeUninit<Records<Grant>> = MaybeUninit::uninit();
    static mut UNIT_POOL: MaybeUninit<Records<UnitPermit>> = MaybeUninit::uninit();
    static mut ROUTE_GRANTS: MaybeUninit<PendPool<Grant>> = MaybeUninit::uninit();
    static mut UNIT_GRANTS: MaybeUninit<PendPool<UnitPermit>> = MaybeUninit::uninit();

    let (mut route_material, mut route_allowance, mut route_receipt) = (None, None, None);
    let (mut unit_material, mut unit_allowance, mut unit_receipt) = (None, None, None);
    let (routes, _, _) = unsafe {
        super::pool::install_at(
            boot,
            ROUTE_RAM,
            &mut *(&raw mut ROUTES),
            &mut route_material,
            &mut route_allowance,
            &mut route_receipt,
        )
    };
    let (units, _, _) = unsafe {
        super::pool::install_at(
            boot,
            UNIT_RAM,
            &mut *(&raw mut UNITS),
            &mut unit_material,
            &mut unit_allowance,
            &mut unit_receipt,
        )
    };
    let edges = unsafe { (&*(&raw const super::EDGE_POOL)).assume_init_ref() };
    let routes = unsafe { (&mut *(&raw mut ROUTE_POOL)).write(routes) };
    let units = unsafe { (&mut *(&raw mut UNIT_POOL)).write(units) };
    let dtb = boot.device_tree().unwrap();
    // The native root transition retains this immutable source in both roots.
    let bytes: &'static [u8] =
        unsafe { slice::from_raw_parts(ptr::with_exposed_provenance(dtb.start), dtb.len()) };
    let tree = metal::description::treaty::devicetree::DeviceTree::new(bytes).unwrap();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let clock =
        unsafe { Counter::admit::<guest::CounterRegister>(timebase, boot.processor() as u64) }
            .unwrap();
    assert!(clock.clock().sample().is_some());
    let early_stack = boot
        .exclusions()
        .entries()
        .find(|entry| entry.occupant == limen_server::entry::boot::Occupant::MajorStack)
        .unwrap()
        .physical;
    let peer = (0..2)
        .find(|processor| {
            *processor != boot.processor()
                && boot
                    .riscv_cpus()
                    .cpu(*processor as u64)
                    .is_some_and(|cpu| cpu.enabled())
        })
        .unwrap();
    let hsm = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .unwrap();
    Funding {
        minor: (peer, hsm),
        early_stack,
        routes: unsafe { (&mut *(&raw mut ROUTE_GRANTS)).write(PendPool::new(routes, edges)) },
        units: unsafe { (&mut *(&raw mut UNIT_GRANTS)).write(PendPool::new(units, edges)) },
        _allowances: [route_allowance.unwrap(), unit_allowance.unwrap()],
        _receipts: [route_receipt.unwrap(), unit_receipt.unwrap()],
        clock,
    }
}

static BOOT_HOOK: hook::Binding<()> =
    hook::Binding::new((), |_, _| unreachable!("all lines masked"));
#[path = "../../material/runtime.rs"]
pub(super) mod runtime;
static PRIMARY: runtime::Storage =
    runtime::Storage::new(RuntimeTrap::new(BOOT_HOOK.entry(), Sources::All));
static SECONDARY: runtime::Storage =
    runtime::Storage::new(RuntimeTrap::new(BOOT_HOOK.entry(), Sources::All));
static MINOR_LOCAL: LocalStorage<8> = LocalStorage::with_idle(Supply::new());
static MINOR: Minor = unsafe { Minor::mapped(runtime::PEER_MINOR, &MINOR_LOCAL) };
static RELEASE_MINOR: AtomicBool = AtomicBool::new(false);
static MINOR_WAITING: AtomicBool = AtomicBool::new(false);
static MINOR_ATTACHED: AtomicBool = AtomicBool::new(false);
static REQUEST_PARKED: AtomicBool = AtomicBool::new(false);
static REQUEST_COMMITTED: AtomicBool = AtomicBool::new(false);
static MINOR_RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(late_dispatch, ());

#[repr(align(4096))]
struct Page([u8; PAGE as usize]);
static mut USER_STACK_PAGE: Page = Page([0; PAGE as usize]);

unsafe extern "C" {
    static limen_seal_first_user: u8;
}

global_asm!(
    r#"
    .pushsection .text.limen.seal_user, "ax", @progbits
    .balign 4096
    .global limen_seal_first_user
limen_seal_first_user:
    li t0, 2
    bne a1, t0, .Lseal_start_bad
    ld s0, 0(a0)
    ld t0, 8(a0)
    li t1, 160
    bne t0, t1, .Lseal_start_bad
    ld t0, 0(s0)
    li t1, {start_magic}
    bne t0, t1, .Lseal_start_bad
    ld t0, 8(s0)
    li t1, 2
    bne t0, t1, .Lseal_start_bad
    ld t0, 32(s0)
    li t1, {clock}
    bne t0, t1, .Lseal_start_bad
    ld s3, 80(s0)
    ld s1, 128(s0)
    ld s2, 136(s0)
    ld t0, 144(s0)
    li t1, {manifest}
    bne t0, t1, .Lseal_start_bad
    ld t1, 152(s0)
    li t2, 32
    bne t1, t2, .Lseal_start_bad
    ld t1, 0(t0)
    li t2, {manifest_magic}
    bne t1, t2, .Lseal_start_bad
    ld t1, 8(t0)
    li t2, 0x2000200002
    bne t1, t2, .Lseal_start_bad
    // Authenticated Recall Identify checks the actual delivered pair.
    li a7, {recall}
    mv a0, s2
    li a1, 0
    li a2, 2
    mv a3, s1
    li a4, 7
    li a5, 0
    ecall
    bnez a0, .Lseal_start_bad
    ld t0, 112(s0)
    bne a1, t0, .Lseal_start_bad
    ld t0, 120(s0)
    bne a2, t0, .Lseal_start_bad
    // Submit the original authorized work and block for its true return.
    li a7, {request}
    mv a0, s1
    li a1, 1
    li a2, 4
    mv a3, s3
    li a4, 0
    li a5, 0
    ecall
    li t0, 0x40000
    bne a0, t0, .Lseal_start_bad
    li a7, {recall}
    mv a0, s2
    li a1, 1
    li a2, 0
    li a3, 0
    li a4, 0
    li a5, 0
    ecall
    li t0, 0x40000
    bne a0, t0, .Lseal_start_bad
    li a7, {forget}
    mv a0, s2
    li a1, 1
    li a2, 0
    ecall
    li t0, 0x60000
    bne a0, t0, .Lseal_start_bad
    li a3, {value}
    j .Lseal_start_exit
.Lseal_start_bad:
    li a3, 0
.Lseal_start_exit:
    li a7, {request}
    li a0, 0
    li a1, 0
    li a2, 2
    li a4, 0
    li a5, 0
    ecall
    unimp
    .popsection
    "#,
    request = const limen_treaty::control::REQUEST,
    recall = const limen_treaty::control::RECALL,
    forget = const limen_treaty::control::FORGET,
    start_magic = const u64::from_le_bytes(*b"SHYRSTRT"),
    manifest_magic = const u64::from_le_bytes(*b"SHYRMNF\0"),
    manifest = const USER_MANIFEST,
    clock = const CLOCK_DOMAIN,
    value = const USER_RETURN,
);

pub(super) fn map_user(tree: &mut tables::Trees) {
    tree.map_user(
        USER_TEXT,
        (&raw const limen_seal_first_user).addr(),
        LeafAccess::ReadExecute,
    );
    tree.map_user(
        USER_STACK,
        unsafe { (&raw const USER_STACK_PAGE.0).addr() },
        LeafAccess::ReadWrite,
    );
    tree.map_user(
        USER_DATA,
        private_stack::ARGUMENT_RAM as usize,
        LeafAccess::ReadOnly,
    );
    tree.map_user(
        USER_MANIFEST,
        (private_stack::ARGUMENT_RAM + PAGE) as usize,
        LeafAccess::ReadOnly,
    );
}

struct BootUnits {
    units: &'static UnitPool,
    room: &'static Room,
    kernel: UnitId,
    user: UnitId,
    work: UnitId,
    original: Context,
    provider: &'static ExecutionProvider,
    route: &'static RouteAccess,
    position: &'static limen_server::basis::unit::FirstAdmission,
    submit_user: HoldingAccess<UnitPermit>,
    context_grant: HoldingAccess<DeckPermit>,
    early_stack: metal::model::PhysicalRange,
    work_object: PublishedUnit,
    first_user: PublishedUnit,
    _cages: [CageOwner; 5],
    minor: (usize, HartService),
    ticks_per_second: u64,
}

static mut FIRST: MaybeUninit<BootUnits> = MaybeUninit::uninit();
use limen_server::units::request::{FirstUser, StartupRoute};
static mut K_WORK: Option<FirstUser> = None;
static mut RUNTIME: Option<&'static Runtime> = None;
static mut PREPARED: MaybeUninit<Prepared> = MaybeUninit::uninit();
static mut BOOT_TABLES: Option<(
    &'static mut private_stack::ResidentCustody,
    tables::BootTables,
    private_stack::Loader,
)> = None;

#[inline(never)]
pub(super) fn enter(
    mut seal: Seal,
    major: Major,
    custody: &'static mut private_stack::ResidentCustody,
    grant: HoldingAccess<DeckPermit>,
    terminal: Terminal,
    original: Context,
    writer: private_stack::ArgumentWriter,
    (funding, early_tables): (&Funding, tables::BootTables),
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
    let binding = custody.execution_binding();
    let dispatchers = unsafe { &mut *(&raw mut DISPATCH) };
    unsafe { runtime::supply(dispatchers) };
    unsafe { runtime::install() };
    let failure = establish_with_stacks(
        major,
        KernelProfile::Context,
        stacks,
        unsafe { &mut *(&raw mut UNITS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatchers,
    )
    .err()
    .expect("an unqualified early dispatcher cannot accept the paged root");
    assert_eq!(failure.reason, EstablishError::Unsupported);
    assert!(failure.dispatchers.supply_minor(1, &MINOR));
    let (units, room, set) = seal
        .establish(
            failure.major,
            binding,
            failure.stacks,
            failure.records,
            failure.admissions,
            failure.participants,
            failure.dispatchers,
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
            limen_server::entry::hook::user(Image {
                entry: USER_TEXT,
                stack: USER_STACK + PAGE as usize,
                arguments: USER_DATA,
                argument_count: 2,
                executable: (USER_TEXT, USER_TEXT + PAGE as usize),
                writable_stack: (USER_STACK, USER_STACK + PAGE as usize),
                readonly: (USER_DATA, USER_MANIFEST + PAGE as usize),
            }),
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
    assert!(funding.clock.clock().sample().is_some());
    write_start(work_handle, description);
    let loader = writer.retire(custody);
    // Neither of the successor's read-only U pages has a writable alias.
    unsafe {
        (&mut *(&raw mut FIRST)).write(BootUnits {
            units,
            room,
            kernel,
            user,
            original,
            work,
            provider,
            route,
            position,
            submit_user,
            context_grant: grant,
            early_stack: funding.early_stack,
            work_object,
            first_user,
            _cages: [kernel_cage, user_cage, work_cage, unit_issuer, route_issuer],
            minor: funding.minor,
            ticks_per_second: funding.clock.clock().frequency().get(),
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
    unsafe { (&raw mut BOOT_TABLES).write(Some((custody, early_tables, loader))) };
    let (peer, hsm) = funding.minor;
    unsafe { MINOR.start(peer, late_minor, 0, &mut Startup::Sbi(hsm)) }.unwrap();
    wait_until(|| MINOR.ready());
    wait_until(|| MINOR_WAITING.load(Acquire));
    unsafe { prepared.enter() }.unwrap()
}

fn first_kernel(current: &mut Current) -> u64 {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(current.id(), first.kernel);
    assert_eq!(Context::current(), Some(first.original));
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

fn write_start(work: u64, route: start::RouteDescription) {
    let address = private_stack::ARGUMENT_WRITER as usize;
    let bytes = unsafe {
        slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut(address), 2 * PAGE as usize)
    };
    bytes.fill(0);
    let manifest = manifest::EMPTY;
    bytes[PAGE as usize..PAGE as usize + manifest.len()].copy_from_slice(&manifest);
    let mut application = [0; 16];
    application[..8].copy_from_slice(&(USER_MANIFEST as u64).to_le_bytes());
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
    bytes[..8].copy_from_slice(&((USER_DATA + 16) as u64).to_le_bytes());
    bytes[8..16].copy_from_slice(&(len as u64).to_le_bytes());
}

fn work_entry(current: &mut Current) -> u64 {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(current.id(), first.work);
    WORK_RETURN
}

fn late_minor(processor: usize, _: usize) -> ! {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(processor, first.minor.0);
    assert_eq!(Context::current(), Some(first.original));
    assert_eq!(MINOR.stack_range().start, runtime::addresses()[1]);
    unsafe { runtime::install() };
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
        MINOR.stack_range()
    );
    participation::attach(room, dispatchers).unwrap();
    let occupancy = entry::enter(runtime.units(), room, dispatchers, runtime.terminal());
    // The original Ready K is fixed to the major's retained owned Context.
    assert_eq!(occupancy, Ok(None));
    let participant = room.local_participation(dispatchers).unwrap();
    MINOR_ATTACHED.store(true, Release);
    wait_until(|| REQUEST_PARKED.load(Acquire));

    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    if !crate::CLOSE_BEFORE_ENTER {
        assert_eq!(
            first.provider.commit_call(first.route, room, dispatchers),
            Ok(true)
        );
    }
    assert_eq!(room.begin_detach(participant), Ok(None));
    room.detach(dispatchers, participant).unwrap();
    // The original accepted effect and its decision both survive here.
    // The departing hart holds no Unit, Room slot or Turn at HART_STOP.
    REQUEST_COMMITTED.store(true, Release);
    unsafe { first.minor.1.stop_current() }.unwrap()
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    let start = time();
    while !ready() {
        assert!(time().wrapping_sub(start) < first.ticks_per_second * 5);
        core::hint::spin_loop();
    }
}

fn time() -> u64 {
    let value;
    unsafe { core::arch::asm!("rdtime {}", out(reg) value, options(nostack, nomem)) };
    value
}

fn schedule(runtime: &'static Runtime, work: FirstUser) -> ! {
    unsafe { (&raw mut K_WORK).write(Some(work)) };
    let first = unsafe { (&*(&raw const FIRST)).assume_init_ref() };
    assert_eq!(Context::current(), Some(first.original));
    let stack = runtime.dispatchers().resident_stack_range().unwrap();
    assert_eq!(stack.start, runtime::addresses()[1]);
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
    let mut stack_departed = limen_server::entry::boot::Retirement::new(first.early_stack);
    assert!(runtime.record_stack_departure(&mut stack_departed));
    let mut other =
        limen_server::entry::boot::Retirement::new(super::extent(ROUTE_RAM, ROUTE_RAM + PAGE));
    assert!(!runtime.record_stack_departure(&mut other));
    let (custody, tables, loader) = unsafe { (&mut *(&raw mut BOOT_TABLES)).take().unwrap() };
    tables.retire(custody);
    static mut RETAINED: MaybeUninit<private_stack::Loader> = MaybeUninit::uninit();
    let loader = loader.successor(custody);
    unsafe { (&mut *(&raw mut RETAINED)).write(loader) };
    write("PASS successor Start prepared after Seal and both temporary writer leaves removed\n");
    assert_eq!(Context::current(), Some(first.original));
    write(
        "PASS Retirement: original Sv39 tables admitted once and old root reissued on the permanent stack\n",
    );
    unsafe {
        (&raw mut RUNTIME).write(Some(runtime));
    }
    let (peer, hsm) = first.minor;
    RELEASE_MINOR.store(true, Release);
    wait_until(|| MINOR_ATTACHED.load(Acquire));
    assert!(MINOR.ready());
    assert_eq!(
        participation::attach(runtime.room(), runtime.dispatchers()),
        Err(participation::Error::Unsupported)
    );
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
    if crate::CLOSE_BEFORE_ENTER {
        // K is gone. The original Ready has already been withdrawn and
        // resubmitted. Shutting the service must still block actual User.
        first.route.shut(Fast).unwrap();
        dispatch(first.user);
        ending::finish_end(units, room, first.user).unwrap();
        let Ok(End::Faulted(fault)) = first.first_user.reap(units, Fast) else {
            panic!("closed service reached User");
        };
        assert_eq!(fault.instruction.unwrap().get(), USER_TEXT as u64);
        REQUEST_PARKED.store(true, Release);
        wait_until(|| REQUEST_COMMITTED.load(Acquire) && hsm.is_stopped(peer).unwrap());
        write("PASS first Enter refused after service closure, Ready withdrawal and K exit\n");
        guest::finish()
    }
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
    assert_eq!(hsm.is_stopped(peer), Ok(false));
    REQUEST_PARKED.store(true, Release);
    wait_until(|| REQUEST_COMMITTED.load(Acquire) && hsm.is_stopped(peer).unwrap());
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
    assert_eq!(hsm.is_stopped(peer), Ok(true));
    write(
        "PASS Provider: original hart stopped after commit, survivor recovered the original return at saturation\n",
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
