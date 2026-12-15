//! RV64 material, processor startup and retirement evidence.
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
use limen_server::{
    basis::nest::DeckPermit,
    entry::{
        boot::{self, observer},
        hook,
    },
    utils::{allocator::treaty::Allowance, sync::treaty::Supply},
};
use metal::{
    boot::treaty::write,
    firmware::treaty::sbi::HartService,
    memory::mmu::treaty::LeafAccess,
    processor::treaty::{InitialEntry, LaunchRecord, RuntimeTrap, Sources, Startup, user::Image},
};
use metal_riscv64::chrono::{counter::Counter, description::RiscvTimebase};
const USER_TEXT: usize = 0x4000_0000;
const USER_STACK: usize = USER_TEXT + 2 * PAGE as usize;
const USER_DATA: usize = USER_TEXT + (1 << 21);
const USER_MANIFEST: usize = USER_DATA + PAGE as usize;
const USER_RETURN: u64 = 0x7872;
const CLOCK_DOMAIN: u64 = 1;

pub(super) const fn window_end() -> u64 {
    private_stack::window_end() + 4 * PAGE
}

pub(super) struct Funding {
    early_stack: metal::model::PhysicalRange,
    allowance: &'static Allowance,
    direct: runtime::Direct,
    clock: Counter<'static>,
    hsm: Option<HartService>,
}

pub(super) fn direct(boot: &guest::Boot<'_>, end: u64) -> runtime::Direct {
    let range = super::extent(end, end + runtime::DIRECT_PAGES * PAGE);
    let evidence = super::retirement(boot, range);
    let mut scratch = [None];
    let region = boot
        .regions(
            metal::model::ByteLength::new(PAGE),
            Some(&evidence),
            &mut scratch,
        )
        .unwrap()
        .entries()
        .next()
        .unwrap();
    assert_eq!(region.physical, range);
    runtime::Direct { region, evidence }
}

pub(super) fn fund(
    boot: &guest::Boot<'_>,
    allowance: &'static Allowance,
    direct: runtime::Direct,
) -> Funding {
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
    observer::record_boot_stack(boot.stack_range());
    let early_stack = boot
        .exclusions()
        .entries()
        .find(|entry| entry.occupant == limen_server::entry::boot::Occupant::MajorStack)
        .unwrap()
        .physical;
    let hsm = (COUNT > 1).then(|| {
        boot.sbi_services()
            .hart_state_management()
            .unwrap()
            .unwrap()
    });
    Funding {
        hsm,
        early_stack,
        allowance,
        direct,
        clock,
    }
}

static BOOT_HOOK: hook::Binding<()> =
    hook::Binding::new((), |_, _| unreachable!("all lines masked"));
#[path = "../../material/runtime.rs"]
pub(super) mod runtime;
const COUNT: usize = crate::PROCESSORS;
static SLOTS: [runtime::Storage; COUNT] =
    [const { runtime::Storage::new(RuntimeTrap::new(BOOT_HOOK.entry(), Sources::All)) }; COUNT];
fn storage(i: usize) -> &'static runtime::Storage {
    &SLOTS[i]
}
static LOCALS: [LocalStorage<8>; COUNT - 1] =
    [const { LocalStorage::with_idle(Supply::new()) }; COUNT - 1];
static mut MINORS: MaybeUninit<[LaunchRecord; COUNT - 1]> = MaybeUninit::uninit();
fn minor(i: usize) -> &'static LaunchRecord {
    unsafe { &(&*(&raw const MINORS)).assume_init_ref()[i] }
}
unsafe fn prepare_minors() {
    unsafe {
        (&mut *(&raw mut MINORS)).write(core::array::from_fn(|i| {
            LaunchRecord::mapped(
                runtime::PEER_DISPATCHER + i * metal::memory::mmu::internal::layout::WIDTH as usize,
                &LOCALS[i],
            )
        }));
    }
}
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
    li t0, 1
    bne a1,t0,.Lfirst
    ld t0,0(a0)
    li t1,{start_magic}
    bne t0,t1,.Lseal_start_bad
    ld t0,80(a0)
    li t1,{message}
    sd t0,-8(sp)
    ld t0,-8(sp)
    bne t0,t1,.Lseal_start_bad
    .if {yield_once}
    li a7,{request}
    li a0,0
    li a1,1
    li a2,1
    li a3,0
    li a4,0
    li a5,0
    ecall
    // The cancelled continuation must never be resumed.
    unimp
    .endif
    li a3,0x7874
    j .Lseal_start_exit
.Lfirst:
    li t0, 2
    bne a1, t0, .Lseal_start_bad
    ld s0, 0(a0)
    ld t0, 8(a0)
    li t1, {encoded}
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
    li s4, {jobs}
    ld t0, 40(s0)
    bne t0, s4, .Lseal_start_bad
    ld t0, 48(s0)
    bne t0, s4, .Lseal_start_bad
    addi s5, s0, 80
    addi s6, s0, {routes}
    ld t0, {arguments}(s0)
    li t1, {manifest}
    bne t0, t1, .Lseal_start_bad
    ld t1, {length}(s0)
    li t2, 32
    bne t1, t2, .Lseal_start_bad
    ld t1, 0(t0)
    li t2, {manifest_magic}
    bne t1, t2, .Lseal_start_bad
    ld t1, 8(t0)
    li t2, 0x2000200002
    bne t1, t2, .Lseal_start_bad
.Lseal_route:
    ld s3, 0(s5)
    ld s1, 40(s6)
    ld s2, 48(s6)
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
    ld t0, 24(s6)
    bne a1, t0, .Lseal_start_bad
    ld t0, 32(s6)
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
    addi s4, s4, -1
    addi s5, s5, 8
    addi s6, s6, 56
    bnez s4, .Lseal_route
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
    yield_once = const matches!(crate::STOP_AT, observer::StopAt::Leaving | observer::StopAt::Vacated) as usize,
    request = const limen_treaty::control::REQUEST,
    recall = const limen_treaty::control::RECALL,
    forget = const limen_treaty::control::FORGET,
    message=const u64::from_le_bytes(*b"success!"),
    start_magic = const u64::from_le_bytes(*b"SHYRSTRT"),
    manifest_magic = const u64::from_le_bytes(*b"SHYRMNF\0"),
    manifest = const USER_MANIFEST,
    clock = const CLOCK_DOMAIN,
    value = const USER_RETURN,
    jobs=const runtime::JOBS,
    encoded=const 96+runtime::JOBS*64,
    routes=const 80+runtime::JOBS*8,
    arguments=const 80+runtime::JOBS*64,
    length=const 88+runtime::JOBS*64,
);

#[inline(never)]
pub(super) fn user_root(
    tree: &mut tables::Owner,
    home: &private_stack::ResidentCustody,
    description: super::RiscvMmu<'static>,
    pool: &'static limen_server::basis::pend::PendPool<DeckPermit>,
    next: Option<usize>,
) -> &'static mut boot::KernelRoot {
    use metal::model::InternalAddress;
    static mut FIRST: boot::UserStorage = boot::UserStorage::new();
    static mut SECOND: boot::UserStorage = boot::UserStorage::new();
    let mut leaves = [
        (
            USER_TEXT,
            (&raw const limen_seal_first_user).addr(),
            LeafAccess::ReadExecute,
        ),
        (
            USER_STACK,
            unsafe { (&raw const USER_STACK_PAGE.0).addr() },
            LeafAccess::ReadWrite,
        ),
        (
            USER_DATA,
            private_stack::ARGUMENT_RAM as usize,
            LeafAccess::ReadOnly,
        ),
        (
            USER_MANIFEST,
            (private_stack::ARGUMENT_RAM + PAGE) as usize,
            LeafAccess::ReadOnly,
        ),
    ];
    let storage = if let Some(base) = next {
        leaves[1].1 = base + PAGE as usize;
        leaves[2].1 = base;
        unsafe { &mut *(&raw mut SECOND) }
    } else {
        unsafe { &mut *(&raw mut FIRST) }
    };
    let leaves = &leaves[..if next.is_some() { 3 } else { 4 }];
    let format = metal_riscv64::mmu::format::internal(tables::FORMAT);
    let (table, id) = unsafe {
        tree.pages
            .user(&mut boot::Tree::<4>::new(format), leaves)
            .ok()
            .unwrap()
    };
    let control = unsafe { super::admit_context(description) }.unwrap();
    unsafe {
        let attempt = storage
            .prepare(control, |control| {
                let mut usage = home
                    .prepare_successor(table, id, control, super::Fast)
                    .unwrap();
                runtime::retain(&mut usage, next.is_some());
                for address in [(&raw const limen_seal_first_user).addr(), super::STABLE] {
                    home.lend_prefix(
                        &mut usage,
                        InternalAddress::new(address as u64),
                        super::Fast,
                    )
                    .unwrap();
                }
                usage
            })
            .unwrap();
        runtime::publish(attempt, pool, next.is_some())
    }
}

pub(super) fn identities(boot: &guest::Boot<'_>) -> [usize; COUNT] {
    let cpus = boot.riscv_cpus();
    let major = boot.processor();
    let mut ids = cpus
        .candidates()
        .filter(|cpu| cpu.enabled())
        .map(|cpu| usize::try_from(cpu.id()).unwrap())
        .filter(|id| *id != major);
    core::array::from_fn(|i| {
        if i == 0 {
            major
        } else {
            ids.next().expect("required enabled processor")
        }
    })
}
static mut BOOT_TABLES: Option<(
    &'static mut private_stack::ResidentCustody,
    tables::BootTables,
    runtime::Loader,
)> = None;

#[inline(never)]
pub(super) fn enter(
    successor: boot::Successor<super::Machine, { tables::NODES }>,
    major: InitialEntry,
    custody: &'static mut private_stack::ResidentCustody,
    original: Context,
    user: &'static mut boot::KernelRoot,
    writer: runtime::Writing,
    (funding, early_tables): (Funding, tables::BootTables),
) -> ! {
    let hsm = funding.hsm;
    unsafe { prepare_minors() };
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
        (&raw mut HARDWARE).write(Some((original, hsm, funding.early_stack)));
        observer::observe(observer::Probe {
            stop_at: crate::STOP_AT,
            loader: runtime::load,
            refund: runtime::refund,
            exercise: runtime::exercise_stack,
            check_context,
            stop,
            stopped,
            time,
            ticks_per_second,
            finish: runtime::finish,
            primary_stack: runtime::addresses()[1],
            local_stack: || runtime::addresses()[1],
            peers: COUNT - 1,
            peer_stack: (COUNT > 1).then(|| minor(0).stack_range().start),
            entry: USER_TEXT,
            close: crate::CLOSE_BEFORE_ENTER,
        });
    }
    let direct = unsafe { runtime::input(funding.allowance, funding.direct) };
    // Keep the Provider and one other peer required in the four-hart image.
    // Only the last slot may reach Server after the original Seal.
    let optional = (COUNT == 4).then(|| runtime::processors().last().unwrap().id);
    let installed = boot::Workload {
        user,
        direct,
        supply: unsafe { runtime::material(optional) },
        payload: unsafe { runtime::payload(image, CLOCK_DOMAIN) },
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
        let loader = unsafe { writer.close(custody) };
        unsafe {
            (&raw mut BOOT_TABLES).write(Some((custody, early_tables, loader)));
        }
    };
    let wake = |minor: &'static LaunchRecord, id, entry: fn(usize, usize) -> !, argument| {
        use metal::processor::treaty::StartError;
        if optional.is_some_and(|peer| peer.get() == id) {
            // Preserve the original entry and argument. Withhold the successful
            // SBI acknowledgement only at the Server delivery boundary.
            unsafe {
                (&raw mut LATE_ENTRY).write(Some(entry));
                minor
                    .start(id, late, argument, &mut Startup::Sbi(hsm.unwrap()))
                    .unwrap();
            }
            // Local Ready must not imply Server arrival or attachment.
            let start = time();
            while !minor.ready() {
                assert!(time().wrapping_sub(start) < ticks_per_second.saturating_mul(10));
                core::hint::spin_loop();
            }
            return boot::Delivery::Unknown;
        }
        match unsafe { minor.start(id, entry, argument, &mut Startup::Sbi(hsm.unwrap())) } {
            Ok(()) => boot::Delivery::Accepted,
            Err(StartError::Unconfirmed(_)) => boot::Delivery::Unknown,
            Err(_) => boot::Delivery::Refused,
        }
    };
    unsafe { successor.installed(major, installed, buffer, close, wake) }
}

static mut LATE_ENTRY: Option<fn(usize, usize) -> !> = None;
static SEALED: AtomicBool = AtomicBool::new(false);

fn late(processor: usize, argument: usize) -> ! {
    // The Major publishes the saved entry exactly once before releasing
    // this hart from retire(). The original mapped launch stays live.
    while !SEALED.load(Acquire) {
        core::hint::spin_loop();
    }
    let entry = unsafe { (&raw const LATE_ENTRY).read().unwrap() };
    let last = runtime::processors().last().unwrap();
    assert_eq!(last.id.get(), processor);
    check_context();
    entry(processor, argument)
}

type Hardware = (Context, Option<HartService>, metal::model::PhysicalRange);
static mut HARDWARE: Option<Hardware> = None;
fn hardware() -> Hardware {
    unsafe { (&raw const HARDWARE).read().unwrap() }
}
fn check_context() {
    assert_eq!(Context::current(), Some(hardware().0));
}
fn stop() -> ! {
    unsafe { hardware().1.unwrap().stop_current() }.unwrap()
}
fn stopped() -> bool {
    runtime::processors()
        .iter()
        .skip(1)
        .all(|p| hardware().1.unwrap().is_stopped(p.id.get()).unwrap())
}
pub(super) fn install_minor(processor: usize) {
    let index = runtime::processors()[1..]
        .iter()
        .position(|p| p.id.get() == processor)
        .unwrap();
    check_context();
    assert!(minor(index).ready());
    assert_eq!(minor(index).stack_range().start, runtime::addresses()[1]);
    unsafe { runtime::install() };
}
fn time() -> u64 {
    let value;
    unsafe { core::arch::asm!("rdtime {}", out(reg) value, options(nostack, nomem)) };
    value
}

pub(super) fn retire(runtime: boot::Departure) {
    let mut stack_departed = limen_server::entry::boot::Retirement::new(hardware().2);
    assert!(runtime.record_stack_departure(&mut stack_departed));
    let mut other = limen_server::entry::boot::Retirement::new(super::extent(
        window_end(),
        window_end() + PAGE,
    ));
    assert!(!runtime.record_stack_departure(&mut other));
    let (custody, tables, loader) = unsafe { (&mut *(&raw mut BOOT_TABLES)).take().unwrap() };
    tables.retire(custody);
    unsafe { (&raw mut RETAINED).write(Some((custody, loader))) };
    assert_eq!(Context::current(), Some(hardware().0));
    if COUNT == 4 {
        // The optional peer is locally Ready but has not called Server yet.
        assert!(unsafe { (&raw const LATE_ENTRY).read().is_some() });
        write(
            "PASS optional peer: Ready before Seal, unknown delivery, Server entry released after retirement\n",
        );
        SEALED.store(true, Release);
    }
    write(
        "PASS Retirement: original Sv39 tables admitted once and old root reissued on the permanent stack\n",
    );
}

static mut RETAINED: Option<(&'static mut private_stack::ResidentCustody, runtime::Loader)> = None;
type Inputs = (
    &'static mut tables::Owner,
    super::RiscvMmu<'static>,
    &'static limen_server::basis::pend::PendPool<DeckPermit>,
);
static mut INPUTS: Option<Inputs> = None;
pub(super) unsafe fn retain(
    tree: &'static mut tables::Owner,
    description: super::RiscvMmu<'static>,
    pool: &'static limen_server::basis::pend::PendPool<DeckPermit>,
) {
    unsafe { (&raw mut INPUTS).write(Some((tree, description, pool))) };
}
#[inline(never)]
fn load() -> (&'static mut boot::KernelRoot, Image) {
    let (home, loader) = unsafe { (&mut *(&raw mut RETAINED)).take().unwrap() };
    let (tree, description, pool) = unsafe { (&mut *(&raw mut INPUTS)).take().unwrap() };
    let base = unsafe { loader.fill(home, tree.allowance) };
    let root = user_root(tree, home, description, pool, Some(base));
    let image = Image {
        entry: USER_TEXT,
        stack: USER_STACK + PAGE as usize,
        arguments: USER_DATA,
        argument_count: 1,
        executable: (USER_TEXT, USER_TEXT + PAGE as usize),
        writable_stack: (USER_STACK, USER_STACK + PAGE as usize),
        readonly: (USER_DATA, USER_DATA + PAGE as usize),
    };
    runtime::retain_home(home);
    (root, image)
}
