//! Native x86 preparation for the shared remote Kernel Unit witness.
use core::{
    arch::asm,
    mem::MaybeUninit,
    ptr::{self, NonNull},
};
use guest::LocalStorage;
use metal::model::{InternalAddress, PhysicalAddress};
use {
    limen_server::{
        basis::{cage::CageStorage, mapping::DeckPermit},
        entry::boot::{Boot, Condition, Retirement},
        utils::sync::treaty::{Supply, TurnMode::Fast},
    },
    metal::{
        boot::treaty,
        memory::mmu::{
            internal::{
                Usage, map_leaf,
                x86_64::{context::Controls, format::Format, installation::admit_root},
            },
            treaty::{LeafAccess, LocalContext, Memory},
        },
        processor::treaty::{LaunchRecord, Stack},
    },
};

#[path = "peer_execution.rs"]
mod execution;
#[path = "../material/memory.rs"]
mod memory;
#[path = "../../../basis/pend/supply.rs"]
#[allow(dead_code)]
mod pend;
#[path = "../../../metal/memory/mmu/internal/owned.rs"]
#[allow(dead_code)]
mod tables;
#[path = "../material/window.rs"]
mod window;

const PAGE: usize = 4096;
const BYTES: usize = 96 * 1024;
const HIGH: usize = 0xffff_8000_0000_0000;
const BASE: usize = HIGH + PAGE;
const MARK: usize = BASE + BYTES;
const VALUE: u64 = 0x31fd_7394_a24c_5e68;

#[repr(C, align(4096))]
struct DispatcherStack(Stack<BYTES>);
#[repr(C, align(4096))]
struct Word([u64; 512]);
static WITNESS: Word = Word([VALUE; 512]);
static mut STACK: DispatcherStack = DispatcherStack(Stack::new());
static MINOR_STACK: Stack<{ 96 * 1024 }> = Stack::new();
static MINOR_LOCAL: LocalStorage<22> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static WINDOW: window::Window<{ tables::PAGES }> = window::Window::new();

static HOME: CageStorage = CageStorage::new();
static mut PEND: pend::Storage<DeckPermit> = pend::Storage::new();
static mut MAJOR_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut MINOR_CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
pub fn reserve() -> Result<(), uefi::Status> {
    uefi_fixture::q35::prepare_minor()?;
    WINDOW.prepare()
}

fn phys(address: usize) -> PhysicalAddress {
    PhysicalAddress::new(address as u64)
}

fn map_stack(leaf: tables::Node, format: Format, mark: bool) {
    let data = (&raw mut STACK).addr();
    assert_eq!(data % PAGE, 0);
    let map = |va: usize, pa: usize, access| {
        unsafe {
            map_leaf(
                leaf.store,
                leaf.id,
                format.index(InternalAddress::new(va as u64), 0).unwrap(),
                phys(pa),
                access,
                Memory::Normal,
                Fast,
            )
        }
        .unwrap()
    };
    for offset in (0..BYTES).step_by(PAGE) {
        map(BASE + offset, data + offset, LeafAccess::ReadWrite);
    }
    if mark {
        map(MARK, (&raw const WITNESS).addr(), LeafAccess::ReadOnly);
    }
}

pub fn check(mut boot: Boot<'_>) -> ! {
    {
        let view = uefi_fixture::check_handoff(&boot, Some(&MINOR));
        let mut startup = uefi_fixture::inspect(&boot, &view);
        unsafe { MINOR.start(uefi_fixture::target(), minor, 0, &mut startup) }.unwrap();
    }
    let range = WINDOW.inspect(&boot);
    let mut evidence = Retirement::new(range);
    unsafe {
        evidence.record(Condition::NoEarlyBorrow);
        evidence.record(Condition::TranslationRetired);
        evidence.record(Condition::DevicesIsolated);
    }
    let (control, format) = unsafe { admit_root(boot.processor()) }.unwrap();
    let original = unsafe { Controls::current() };
    let control = unsafe { (&mut *(&raw mut MAJOR_CONTROL)).write(control) };
    let format_kind = metal_x86_64::mmu::format::internal(format);
    let mut tree = unsafe { tables::Tree::prepare(&boot, range, &evidence, format_kind, 6) };
    let high = InternalAddress::new(HIGH as u64);
    let indices = [1, 2, 3].map(|level| format.index(high, level).unwrap());
    map_stack(tree.nodes[0], format, true);
    tree.link(indices);
    let extent = |index: usize, count: usize| {
        let base = range.start().get() + (index * PAGE) as u64;
        memory::extent(base, base + (count * PAGE) as u64)
    };
    let other = core::array::from_fn::<_, 4, _>(|level| unsafe {
        tree.prepare_node(format_kind, level, extent(6 + level, 1))
    });
    map_stack(other[0], format, false);
    for (level, index) in indices.into_iter().enumerate() {
        let parent = other[level + 1];
        let child = other[level];
        parent
            .store
            .link_child(parent.id, index, child.store, child.id, Fast)
            .unwrap();
    }
    let initial =
        unsafe { (&mut *(&raw mut PEND)).fund(tree.allowance, extent(10, 2), memory::mapped) };
    let old = NonNull::new(ptr::with_exposed_provenance_mut(original.cr3)).unwrap();
    let root = tree.nodes[3];
    let mut active =
        unsafe { Usage::prepare_shared(root.store, root.id, control, old, 0, Fast) }.unwrap();
    unsafe { active.install() }.unwrap();
    let cage = boot
        .take_root_cage_seed()
        .unwrap()
        .publish(&HOME)
        .ok()
        .unwrap();
    let terminal = boot.terminal();
    core::hint::black_box(&tree);
    execution::exercise(
        active,
        &cage,
        &initial,
        (other[3].store, other[3].id),
        boot.take_major().unwrap(),
        terminal,
        report,
        || {
            for node in tree.nodes.iter().chain(&other) {
                assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
            }
        },
    )
}

fn report() {
    treaty::write(
        "PASS x86 cross-root Kernel Unit: actual K/T/K twice, Yield then original frame, Leave only after K restored\n",
    );
}

fn minor(cpu: usize, _: usize) -> ! {
    uefi_fixture::check_minor(&MINOR, cpu);
    let (table, id) = execution::anchor();
    let original = unsafe { Controls::current() }.cr3;
    let (control, _) = unsafe { admit_root(cpu) }.unwrap();
    let control = unsafe { (&mut *(&raw mut MINOR_CONTROL)).write(control) };
    let k = table.material(id).unwrap().1.start();
    let expected = unsafe { control.prepare_root(k) }.unwrap();
    let old = NonNull::new(ptr::with_exposed_provenance_mut(original)).unwrap();
    let mut kernel = unsafe { Usage::prepare_shared(table, id, control, old, 0, Fast) }.unwrap();
    unsafe { kernel.install() }.unwrap();
    unsafe { execution::run(kernel, expected) }
}

fn native_root() -> u64 {
    unsafe { Controls::current() }.cr3 as u64
}

fn stack_pointer() -> usize {
    let sp;
    unsafe { asm!("mov {}, rsp", out(reg) sp, options(nostack, nomem, preserves_flags)) };
    sp
}

fn check_guard() {}
