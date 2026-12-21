//! Native Arm preparation for the shared remote Kernel Unit witness.
use core::{
    arch::asm,
    mem::MaybeUninit,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Release},
    },
};
use guest::LocalStorage;
use {
    limen_server::{
        basis::mapping::DeckPermit,
        utils::sync::treaty::{Supply, TurnMode::Fast},
    },
    metal::{
        boot::treaty,
        memory::mmu::{
            internal::{Usage, aarch64::context::Controls},
            treaty::LocalContext,
        },
        processor::treaty::{LaunchRecord, Stack},
    },
};

use super::{
    super::{super::BOOT_PAGES, PAGE, UnitStartup, native, tables},
    Plan, admit, branch, pend, round_trip,
};

#[path = "../peer_execution.rs"]
mod execution;

const BASE: usize = round_trip::STACK;
const BYTES: usize = round_trip::TOP - BASE;
const MARK: usize = round_trip::WORD;
const VALUE: u64 = round_trip::TARGET;

static MINOR_STACK: Stack<{ 96 * 1024 }> = Stack::new();
static MINOR_LOCAL: LocalStorage<22> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static mut MINOR_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static UPPER: AtomicU64 = AtomicU64::new(0);
static BOOT_LOWER: AtomicU64 = AtomicU64::new(0);

pub(super) fn check(
    plan: &mut Plan,
    format: native::Format,
    kernel: [tables::Node; 4],
    launch: UnitStartup,
    control: &'static mut LocalContext<'static>,
    original: Controls,
    funding: &pend::Funding<DeckPermit>,
) -> ! {
    let UnitStartup {
        mut startup,
        major,
        terminal,
    } = launch;
    UPPER.store(original.ttbr1, Release);
    BOOT_LOWER.store(original.ttbr0, Release);
    let cpu = uefi_fixture::target();
    // Start on the still-current boot pair. No runtime Lower is installed
    // on either processor at this point.
    unsafe { MINOR.start(cpu, minor, 0, &mut startup) }.unwrap();
    let target = round_trip::page(plan, format, 3, 19);
    let target_nodes = round_trip::marker(
        plan,
        format,
        target,
        16,
        plan.image.base + (BOOT_PAGES + round_trip::PAGES - 1) * PAGE,
    );
    let mut active = unsafe {
        Usage::prepare_boot_lower(target.store, target.id, control, branch(original), Fast)
    }
    .unwrap();
    unsafe { active.install() }.unwrap();
    execution::exercise(
        active,
        &plan.cage,
        funding,
        (kernel[3].store, kernel[3].id),
        major,
        terminal,
        report,
        || {
            for node in kernel.iter().chain(&target_nodes) {
                assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
            }
        },
    )
}

fn report() {
    treaty::write(
        "PASS Arm cross-root Kernel Unit: actual K/T/K twice, fixed Upper and guarded dispatcher, Yield then original frame, Leave only after K restored\n",
    );
}

fn minor(cpu: usize, _: usize) -> ! {
    uefi_fixture::check_minor(&MINOR, cpu);
    let original = unsafe { Controls::current() };
    assert_eq!(native_root(), BOOT_LOWER.load(Acquire));
    let (table, id) = execution::anchor();
    let control = admit(cpu, original);
    let control = unsafe { (&mut *(&raw mut MINOR_CONTROL)).write(control) };
    let root = table.material(id).unwrap().1.start();
    let expected = unsafe { control.prepare_root(root) }.unwrap();
    let mut usage =
        unsafe { Usage::prepare_boot_lower(table, id, control, branch(original), Fast) }.unwrap();
    unsafe { usage.install() }.unwrap();
    assert_eq!(native_root(), root.get());
    let marker = core::ptr::with_exposed_provenance::<u64>(MARK);
    assert_eq!(
        unsafe { marker.read_volatile() },
        super::super::super::VALUE
    );
    unsafe { execution::run(usage, expected) }
}

fn native_root() -> u64 {
    let controls = unsafe { Controls::current() };
    assert_eq!(controls.ttbr1, UPPER.load(Acquire));
    controls.ttbr0
}

#[inline(always)]
fn stack_pointer() -> usize {
    let sp;
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nostack, nomem, preserves_flags)) };
    sp
}

fn check_guard() {
    unsafe { native::expect_unmapped(BASE - PAGE) };
}
