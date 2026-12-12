//! RV64 material, processor startup and retirement evidence.
use super::{Context, PAGE, private_stack, tables};
use core::{arch::global_asm, mem::MaybeUninit, ptr, slice};
use guest::LocalStorage;
use limen_server::{
    basis::{
        nest::DeckPermit,
        pend::{HoldingAccess, Pend, PendPool},
        unit::UnitPermit,
    },
    entry::{
        boot::{self, observer},
        hook,
    },
    units::request::Grant,
    utils::{
        allocator::treaty::{
            Allowance,
            pool::{GroupReceipt, GroupSlot, Pool, Stable},
        },
        sync::treaty::Supply,
    },
};
use metal::{
    boot::treaty::write,
    firmware::treaty::sbi::HartService,
    memory::mmu::treaty::LeafAccess,
    processor::treaty::{Major, Minor, RuntimeTrap, Sources, Startup, user::Image},
};
use metal_riscv64::chrono::{counter::Counter, description::RiscvTimebase};
const USER_TEXT: usize = 0x4000_0000;
const USER_STACK: usize = USER_TEXT + 2 * PAGE as usize;
const USER_DATA: usize = USER_TEXT + 3 * PAGE as usize;
const USER_MANIFEST: usize = USER_DATA + PAGE as usize;
const USER_RETURN: u64 = 0x7872;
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
    let peer = peer(boot);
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

pub(super) fn peer(boot: &guest::Boot<'_>) -> usize {
    let peer = (0..2)
        .find(|processor| {
            *processor != boot.processor()
                && boot
                    .riscv_cpus()
                    .cpu(*processor as u64)
                    .is_some_and(|cpu| cpu.enabled())
        })
        .unwrap();
    peer
}
static mut BOOT_TABLES: Option<(
    &'static mut private_stack::ResidentCustody,
    tables::BootTables,
    private_stack::Loader,
)> = None;

#[inline(never)]
pub(super) fn enter(
    successor: boot::Successor<super::Machine>,
    major: Major,
    custody: &'static mut private_stack::ResidentCustody,
    grant: HoldingAccess<DeckPermit>,
    original: Context,
    writer: private_stack::ArgumentWriter,
    (funding, early_tables): (&Funding, tables::BootTables),
) -> ! {
    let binding = custody.execution_binding();
    let (peer, hsm) = funding.minor;
    let ticks_per_second = funding.clock.clock().frequency().get();
    assert!(funding.clock.clock().sample().is_some());
    let image = Image {
        entry: USER_TEXT,
        stack: USER_STACK + PAGE as usize,
        arguments: USER_DATA,
        argument_count: 2,
        executable: (USER_TEXT, USER_TEXT + PAGE as usize),
        writable_stack: (USER_STACK, USER_STACK + PAGE as usize),
        readonly: (USER_DATA, USER_MANIFEST + PAGE as usize),
    };
    unsafe {
        runtime::install();
        (&raw mut HARDWARE).write(Some((original, peer, hsm, funding.early_stack)));
        observer::observe(observer::Probe {
            check_context,
            stop,
            stopped,
            time,
            ticks_per_second,
            finish: guest::finish,
            primary_stack: runtime::addresses()[1],
            peer_stack: MINOR.stack_range().start,
            entry: USER_TEXT,
            close: crate::CLOSE_BEFORE_ENTER,
        });
    }
    let installed = boot::Installed {
        binding,
        grant,
        supply: unsafe { runtime::material(funding.routes, funding.units) },
        payload: boot::Payload {
            image,
            work: observer::work_entry,
            manifest: &limen_treaty::manifest::EMPTY,
            clock_domain: CLOCK_DOMAIN,
        },
        time,
        ticks_per_second,
    };
    let buffer = unsafe {
        slice::from_raw_parts_mut(
            ptr::with_exposed_provenance_mut(private_stack::ARGUMENT_WRITER as usize),
            2 * PAGE as usize,
        )
    };
    let close = || {
        let loader = writer.retire(custody);
        unsafe {
            (&raw mut BOOT_TABLES).write(Some((custody, early_tables, loader)));
        }
    };
    let wake = |id, entry, argument| {
        assert_eq!(id, peer);
        unsafe { MINOR.start(peer, entry, argument, &mut Startup::Sbi(hsm)) }.unwrap();
    };
    unsafe { successor.installed(major, installed, buffer, close, wake) }
}

type Hardware = (Context, usize, HartService, metal::model::PhysicalRange);
static mut HARDWARE: Option<Hardware> = None;
fn hardware() -> Hardware {
    unsafe { (&raw const HARDWARE).read().unwrap() }
}
fn check_context() {
    assert_eq!(Context::current(), Some(hardware().0));
}
fn stop() -> ! {
    unsafe { hardware().2.stop_current() }.unwrap()
}
fn stopped() -> bool {
    let (_, peer, hsm, _) = hardware();
    hsm.is_stopped(peer).unwrap()
}
pub(super) fn install_minor(processor: usize) {
    assert_eq!(processor, hardware().1);
    check_context();
    assert_eq!(MINOR.stack_range().start, runtime::addresses()[1]);
    unsafe { runtime::install() };
}
fn time() -> u64 {
    let value;
    unsafe { core::arch::asm!("rdtime {}", out(reg) value, options(nostack, nomem)) };
    value
}

pub(super) fn retire(runtime: boot::Departure) {
    let mut stack_departed = limen_server::entry::boot::Retirement::new(hardware().3);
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
    assert_eq!(Context::current(), Some(hardware().0));
    write(
        "PASS Retirement: original Sv39 tables admitted once and old root reissued on the permanent stack\n",
    );
}
