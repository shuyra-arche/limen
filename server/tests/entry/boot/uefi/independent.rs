//! Two installed CPU Contexts in one Nest, each with its own original tree.
use super::memory::{self, extent};
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicPtr, AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use limen_server::basis::nest::ProjectionStorage;
use limen_server::basis::nest::{ContextClose, ContextPublication};
use limen_server::cross::mapping::internal::{ContextSlot, Progress as CpuProgress};
use limen_server::{
    basis::{
        nest::{self, ContextStorage, MappingStorage, Nest, Progress, SpanStorage},
        pend::{HoldingSlot, RootSupply},
    },
    entry::boot::{Boot, Retirement},
    metal::{
        memory::mmu::{
            internal::{InternalFormat, QualifiedRoot, Usage, map_leaf},
            treaty::{LeafAccess, LocalContext, Memory},
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{PhysicalAddress, PhysicalRange};
#[path = "../../../metal/memory/mmu/internal/owned.rs"]
mod tree;
#[path = "../../../basis/pend/supply.rs"]
mod pend_supply;
#[path = "../../../basis/nest/retirement_owner.rs"]
mod retirement_owner;
pub(super) const PAGES: usize = tree::PAGES;
const PAGE: u64 = 4096;
#[repr(C, align(4096))]
struct Word([u64; 512]);
static mut PRIMARY: Word = Word([101; 512]);
static SECONDARY: Word = Word([202; 512]);
static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPPINGS: MappingStorage<1> = MappingStorage::new();
static mut PROJECTIONS: ProjectionStorage<1> = ProjectionStorage::new();
static mut CONTEXTS: ContextStorage<3> = ContextStorage::new();
static GRANT: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
static mut CONTEXT_SUPPLY: pend_supply::Storage<nest::ContextPermit> = pend_supply::Storage::new();
static mut CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
static mut SLOT: MaybeUninit<ContextSlot> = MaybeUninit::uninit();

struct Input {
    nest: &'static Nest,
    id: nest::ContextId,
    address: u64,
    root: PhysicalAddress,
    source: &'static limen_server::cross::mapping::internal::Source,
}
static INPUT: AtomicPtr<Input> = AtomicPtr::new(core::ptr::null_mut());
static COMMAND: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);
fn wait(state: &AtomicUsize, expected: usize) {
    while state.load(Acquire) != expected {
        core::hint::spin_loop();
    }
}
fn command(n: usize) {
    COMMAND.store(n, Release);
    wait(&DONE, n);
}

#[cfg(target_arch = "x86_64")]
unsafe fn admit(cpu: usize) -> (LocalContext<'static>, InternalFormat) {
    let (control, format) = unsafe {
        limen_server::metal::memory::mmu::internal::x86_64::installation::admit_root(cpu)
    }
    .unwrap();
    (control, InternalFormat::X86_64(format))
}
#[cfg(target_arch = "aarch64")]
unsafe fn admit(cpu: usize) -> (LocalContext<'static>, InternalFormat) {
    let (control, format) = unsafe {
        limen_server::metal::memory::mmu::internal::aarch64::installation::admit_inactive_upper(cpu)
    }
    .unwrap();
    (control, InternalFormat::Aarch64(format))
}

#[cfg(target_arch = "x86_64")]
fn firmware(control: &LocalContext<'_>) -> core::ptr::NonNull<u64> {
    let root = control.current().unwrap().root().unwrap();
    core::ptr::NonNull::new(core::ptr::with_exposed_provenance_mut(root.get() as usize)).unwrap()
}
fn physical(word: *const Word) -> u64 {
    let addr = word.addr() as u64;
    #[cfg(target_arch = "aarch64")]
    {
        let par: u64;
        unsafe {
            core::arch::asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) addr,out(reg) par,options(nostack))
        };
        assert_eq!(par & 1, 0);
        return par & 0x0000_ffff_ffff_f000;
    }
    #[cfg(target_arch = "x86_64")]
    {
        addr
    }
}
fn actual_root() -> u64 {
    #[cfg(target_arch = "aarch64")]
    {
        unsafe { limen_server::metal::memory::mmu::internal::aarch64::context::Controls::current() }
            .ttbr1
    }
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { limen_server::metal::memory::mmu::internal::x86_64::context::Controls::current() }
            .cr3 as u64
    }
}

pub(super) unsafe fn check(boot: &Boot<'_>, range: PhysicalRange, evidence: &Retirement) {
    let (mut control, format) = unsafe { admit(boot.processor()) };
    let predecessor = control.current().unwrap();
    let mut tree = unsafe { tree::Tree::prepare(boot, range, evidence, format, 6) };
    let context_funding = unsafe {
        (&mut *(&raw mut CONTEXT_SUPPLY)).fund(
            tree.allowance,
            extent(range.end().get() - 2 * PAGE, range.end().get()),
            memory::mapped,
        )
    };
    let context_supply = context_funding.pend;
    #[cfg(target_arch = "x86_64")]
    let (branch, address) = {
        let old = firmware(&control);
        let index = (1..256)
            .find(|i| unsafe { old.as_ptr().add(*i).read_volatile() } == 0)
            .unwrap();
        (index, (index as u64) << 39)
    };
    #[cfg(target_arch = "aarch64")]
    let (branch, address) = (0, 0xffff_0000_0000_0000u64);
    let primary = physical(&raw const PRIMARY);
    let secondary = physical(&raw const SECONDARY);
    assert_ne!(primary, secondary);
    assert!(
        boot.image().covers(extent(primary, primary + PAGE))
            && boot.image().covers(extent(secondary, secondary + PAGE))
    );
    let [leaf, _, _, root] = tree.nodes;
    unsafe {
        map_leaf(
            leaf.store,
            leaf.id,
            0,
            PhysicalAddress::new(primary),
            LeafAccess::ReadWrite,
            Memory::Normal,
            Fast,
        )
    }
    .unwrap();
    tree.link([0, 0, branch]);
    let primary_charge = tree.allowance.balance().unwrap();
    let nodes: [tree::Node; 4] = core::array::from_fn(|level| {
        let start = range.start().get() + (6 + level as u64) * PAGE;
        unsafe { tree.prepare_node(format, level, extent(start, start + PAGE)) }
    });
    let remote = nodes[3];
    unsafe {
        map_leaf(
            nodes[0].store,
            nodes[0].id,
            0,
            PhysicalAddress::new(secondary),
            LeafAccess::ReadOnly,
            Memory::Normal,
            Fast,
        )
    }
    .unwrap();
    for (level, index) in [0, 0, branch].into_iter().enumerate() {
        let parent = nodes[level + 1];
        let child = nodes[level];
        parent
            .store
            .link_child(parent.id, index, child.store, child.id, Fast)
            .unwrap();
    }
    let charged = tree.allowance.balance().unwrap();
    let remote_root = remote.store.material(remote.id).unwrap().1.start();
    let remote_tree = unsafe { QualifiedRoot::prepare(remote.store, remote.id, Fast) }.unwrap();
    #[cfg(target_arch = "x86_64")]
    let mut active = {
        let old = firmware(&control);
        unsafe { Usage::prepare_shared(root.store, root.id, &mut control, old, 0, Fast) }
    }
    .unwrap();
    #[cfg(target_arch = "aarch64")]
    let mut active = unsafe { Usage::prepare(root.store, root.id, &mut control, Fast) }.unwrap();
    unsafe { active.install() }.unwrap();
    let major_root = actual_root();
    assert_ne!(major_root, remote_root.get());
    static mut ASSOCIATIONS: limen_server::basis::nest::AssociationStorage<2> =
        limen_server::basis::nest::AssociationStorage::new();
    let nest: &'static Nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPPINGS),
                &mut *(&raw mut PROJECTIONS),
                &mut *(&raw mut CONTEXTS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        )
    };
    static INITIAL: HoldingSlot<nest::ContextPermit> = HoldingSlot::new();
    static QUALIFICATION: nest::Qualification = nest::Qualification::new();
    static PROCESSOR_SOURCE: limen_server::cross::mapping::internal::Source =
        limen_server::cross::mapping::internal::Source::new(&QUALIFICATION);
    static mut EFFECTS: limen_server::cross::mapping::internal::Effects<1> =
        limen_server::cross::mapping::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    use limen_server::basis::{
        cage::{CageStorage, ObjectRoots},
        nest::{NestClose, NestDestination},
    };
    static HOME: CageStorage = CageStorage::new();
    static mut ROOTS: ObjectRoots<16> = ObjectRoots::new();
    // The guest lends these permanent positions exclusively to this Nest.
    static NEST_CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    let home = HOME.create().unwrap();
    let destination = NestDestination::new(home.directory(), &NEST_CLOSE);
    let (mut owner, initial, _, object) = nest
        .publish(
            destination,
            active,
            effects,
            &PROCESSOR_SOURCE,
            {
                static CLOSE: ContextClose = ContextClose::new();
                ContextPublication::new(RootSupply::new(context_supply, &INITIAL), &CLOSE)
            },
            Fast,
        )
        .ok()
        .unwrap();
    assert_eq!(
        nest.inspect_context(initial, Fast),
        nest.observe_context(owner.context())
    );
    let (mut peer_custody, grant, _) = owner
        .create_context(
            remote_tree,
            {
                static CLOSE: ContextClose = ContextClose::new();
                ContextPublication::new(RootSupply::new(context_supply, &GRANT), &CLOSE)
            },
            Fast,
        )
        .ok()
        .unwrap();
    let id = peer_custody.context();
    assert_ne!(id, owner.context());
    assert_eq!(id.nest(), owner.context().nest());
    let cpu = uefi_fixture::target();
    static PEER_SOURCE: limen_server::cross::mapping::internal::Source =
        limen_server::cross::mapping::internal::Source::new(&QUALIFICATION);
    peer_custody.offer(cpu, &PEER_SOURCE).unwrap();
    let input = Input {
        nest,
        id,
        address,
        root: remote_root,
        source: &PEER_SOURCE,
    };
    INPUT.store(core::ptr::from_ref(&input).cast_mut(), Release);
    command(1);
    assert_eq!(
        peer_custody.observe_use(),
        Ok(Some(
            limen_server::cross::mapping::internal::Use::Installed(cpu)
        ))
    );
    assert_eq!(unsafe { (address as *const u64).read_volatile() }, 101);
    unsafe { (address as *mut u64).write_volatile(303) };
    command(2);
    owner.nest().shut_context(id).unwrap();
    assert_eq!(peer_custody.advance_retirement(), Ok(Progress::Pending));
    assert_eq!(tree.allowance.balance(), Ok(charged));
    assert_eq!(remote.store.locate(remote.allocation), Ok(Some(remote.id)));
    command(3);
    assert_eq!(
        peer_custody.observe_use(),
        Ok(Some(limen_server::cross::mapping::internal::Use::Returned))
    );
    for _ in 0..64 {
        if peer_custody.advance_retirement().unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_context(id), Err(nest::Error::Gone));
    assert_eq!(tree.allowance.balance(), Ok(primary_charge));
    assert_eq!(actual_root(), major_root);
    assert_eq!(unsafe { (address as *const u64).read_volatile() }, 303);
    grant.release().unwrap();
    initial.release().unwrap();
    for original in [grant, initial] {
        retirement_owner::root(original.pend_id(), |cursor| {
            object.discover_root(context_supply, cursor, 64)
        })
        .reclaim(Fast)
        .unwrap();
    }
    unsafe { context_funding.finish() };
    owner.begin_delete().unwrap();
    owner.begin_drain().unwrap();
    for _ in 0..64 {
        if unsafe { owner.advance_retirement() }.unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Retired));
    drop(owner);
    assert_eq!(control.current(), Some(predecessor));
    tree.settle();
    limen_server::metal::platform::boot::treaty::write(
        "PASS independent-cpu contexts=2 concurrent-roots=2 same-address=1 independent-retirement=1 original-refund=1\n",
    );
}

pub(super) fn run(cpu: usize) {
    wait(&COMMAND, 1);
    let input = unsafe { &*INPUT.load(Acquire) };
    let (nest, id, address, root) = (input.nest, input.id, input.address, input.root);
    let original = actual_root();
    let (control, _) = unsafe { admit(cpu) };
    let control = unsafe { (&mut *(&raw mut CONTROL)).write(control) };
    static mut PEER_EFFECTS: limen_server::cross::mapping::internal::Effects<1> =
        limen_server::cross::mapping::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut PEER_EFFECTS) };
    #[cfg(target_arch = "x86_64")]
    let slot = {
        let old = firmware(control);
        let native = unsafe {
            limen_server::metal::memory::mmu::internal::usage::Control::with_firmware_branch(
                control, old, 0,
            )
        };
        ContextSlot::from_control(native, effects)
    };
    #[cfg(target_arch = "aarch64")]
    let slot = ContextSlot::new(control, effects);
    let slot = unsafe { (&mut *(&raw mut SLOT)).write(slot) };
    slot.claim(nest, id, input.source).unwrap();
    for _ in 0..12 {
        if unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Installed {
            break;
        }
    }
    assert_eq!(actual_root(), root.get());
    assert_eq!(unsafe { (address as *const u64).read_volatile() }, 202);
    DONE.store(1, Release);
    wait(&COMMAND, 2);
    assert_eq!(unsafe { (address as *const u64).read_volatile() }, 202);
    DONE.store(2, Release);
    wait(&COMMAND, 3);
    for _ in 0..12 {
        if unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Returned {
            break;
        }
    }
    assert_eq!(actual_root(), original);
    DONE.store(3, Release);
}
