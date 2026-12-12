//! Real UEFI startup, independent boot-root retirement and Provider handoff.

#[path = "../../../material/memory.rs"]
mod memory;
#[path = "../../../../../metal/memory/mmu/internal/owned.rs"]
#[allow(dead_code)] // The sealed owner retains its active stock until guest completion.
mod paid;
#[path = "../../../../../basis/pend/supply.rs"]
#[allow(dead_code)] // The installed grants remain resident until guest completion.
mod pend;
mod scenario;
mod user;
#[path = "../../../material/window.rs"]
mod window;
#[cfg(target_arch = "x86_64")]
mod x86_stop;

use crate::address::{Image as Pe, Tables, native};
#[cfg(target_arch = "aarch64")]
use core::arch::asm;
use core::{mem::MaybeUninit, ptr, slice};
use guest::Boot;
use memory::{extent, mapped};

use metal::memory::mmu::internal::{layout::Pages, map_leaf};
use metal::model::{ByteLength, PhysicalAddress, PhysicalRange};
use metal_platform::uefi::ProcessorMasking;
use {
    limen_server::{
        basis::{
            cage::CageOwner,
            nest::{DeckPermit, NestClose},
        },
        entry::{
            boot::{self, Condition, Departure, Occupant, Retirement},
            hook,
        },
        utils::{
            allocator::treaty::RegionDescription,
            sync::treaty::{Supply, TurnMode::Fast},
        },
    },
    metal::{
        boot::treaty::write,
        memory::mmu::{
            internal::{InternalFormat, QualifiedRoot, Usage},
            treaty::{LeafAccess, LocalContext, Memory, Privilege},
        },
        processor::treaty::{Minor, ProcessorLocalStorage, RuntimeTrap},
    },
};

const PAGE: usize = 4096;
const TABLES: usize = 32;
const ARENA: usize = 2 * TABLES + 4 + 48 + runtime::DIRECT_PAGES as usize;
static WINDOW: window::Window<ARENA> = window::Window::new();
#[path = "../../../material/runtime.rs"]
mod runtime;
const COUNT: usize = 2;
fn storage(i: usize) -> &'static runtime::Storage {
    [&PRIMARY, &SECONDARY][i]
}
fn minor(i: usize) -> &'static Minor {
    [&MINOR][i]
}
static PRIMARY: runtime::Storage = runtime::Storage::new(primary_trap());
static SECONDARY: runtime::Storage = runtime::Storage::new(peer_trap());
#[cfg(target_arch = "aarch64")]
const fn peer_trap() -> RuntimeTrap {
    RuntimeTrap::new(HOOK.entry())
}
#[cfg(target_arch = "x86_64")]
const fn peer_trap() -> RuntimeTrap {
    RuntimeTrap::new(48, HOOK.entry())
}
static LOCAL: ProcessorLocalStorage<
    limen_server::utils::sync::treaty::Supply<16>,
    ProcessorMasking,
> = ProcessorLocalStorage::with_idle(Supply::new());
static MINOR: Minor = unsafe { Minor::mapped(runtime::PEER_MINOR, &LOCAL) };
#[cfg(target_arch = "aarch64")]
static mut PSCI: Option<metal::firmware::treaty::psci::Psci> = None;
static HOOK: hook::Binding<()> =
    hook::Binding::new((), |_, _| panic!("unappointed startup interrupt"));
#[cfg(target_arch = "aarch64")]
const fn primary_trap() -> RuntimeTrap {
    RuntimeTrap::new(HOOK.entry())
}
#[cfg(target_arch = "x86_64")]
static USER_IST: metal::processor::treaty::Stack<{ 16 * 1024 }> =
    metal::processor::treaty::Stack::new();
#[cfg(target_arch = "x86_64")]
const fn primary_trap() -> RuntimeTrap {
    RuntimeTrap::with_user(48, HOOK.entry(), &USER_IST)
}

struct OldTables {
    region: RegionDescription,
    root: usize,
    stack: PhysicalRange,
    owner: paid::Tree,
    format: InternalFormat,
}
static mut RETIRING: Option<OldTables> = None;
static mut ACTIVE: (usize, usize) = (0, 0);

pub fn reserve() -> Result<(), uefi::Status> {
    #[cfg(target_arch = "x86_64")]
    uefi_fixture::q35::prepare_minor()?;
    WINDOW.prepare()
}

fn prepare_map(
    machine: &native::Machine,
    image: &Pe<'_>,
    base: usize,
    mapped_tables: PhysicalRange,
    allocator: PhysicalRange,
) -> (usize, usize) {
    let mut tables = Tables { base, used: 0 };
    let (lower, upper) = machine.roots(&mut tables, image);
    machine.retain_window(&mut tables, lower, allocator);
    let (format, levels) = machine.low();
    #[cfg(target_arch = "x86_64")]
    {
        // H0 writes the reset prefix through a non-executable mapping.
        // The AP executes it only under the retained firmware identity root.
        let reset = uefi_fixture::q35::reset_page();
        tables.map_with_rights(
            format,
            lower,
            levels,
            reset,
            reset,
            LeafAccess::ReadWrite,
            Memory::Normal,
            Privilege::Kernel,
        );
        let address = x86_stop::apic();
        tables.map_with_rights(
            format,
            lower,
            levels,
            address,
            address,
            LeafAccess::ReadWrite,
            Memory::Device,
            Privilege::Kernel,
        );
    }
    for address in
        (mapped_tables.start().get() as usize..mapped_tables.end().get() as usize).step_by(PAGE)
    {
        #[cfg(target_arch = "x86_64")]
        if address == lower {
            // retain_window already supplies the original PML4 read-only.
            continue;
        }
        tables.map_with_rights(
            format,
            lower,
            levels,
            address,
            address,
            LeafAccess::ReadWrite,
            Memory::Normal,
            Privilege::Kernel,
        );
    }
    assert!(tables.used <= TABLES);
    (lower, upper)
}

pub struct Machine {
    startup: uefi_fixture::Startup,
    ticks_per_second: u64,
    ram: PhysicalRange,
    delayed: runtime::Direct,
    protected: Pages,
}
unsafe impl boot::Platform for Machine {
    unsafe fn install_minor(processor: usize) {
        uefi_fixture::check_minor(&MINOR, processor);
        check_context();
        assert_eq!(MINOR.stack_range().start, runtime::addresses()[1]);
        unsafe { runtime::install() };
    }
    fn retire(departure: Departure) {
        retire(&departure)
    }
    unsafe fn reserve(boot: &Boot<'_>) -> (Self, boot::Geometry) {
        let view = uefi_fixture::check_handoff(boot, None);
        // The launch SP is virtual. Qualify the original physical backing here
        // and check the exact translated SP again on the entering processor.
        let backing = SECONDARY.minor.range();
        assert!(
            boot.image()
                .covers(extent(backing.start as u64, backing.end as u64))
        );
        let major_stack = boot.stack_range();
        assert!(major_stack.end <= backing.start || backing.end <= major_stack.start);
        assert!(backing.start.is_multiple_of(PAGE) && backing.end.is_multiple_of(PAGE));
        let startup = uefi_fixture::inspect(boot, &view);
        let peer = uefi_fixture::target();
        #[cfg(target_arch = "aarch64")]
        let ticks_per_second = {
            let frequency: u64;
            unsafe { asm!("mrs {}, cntfrq_el0", out(reg) frequency, options(nomem, nostack)) };
            let metal::processor::treaty::Startup::Psci(service) = startup;
            unsafe { (&raw mut PSCI).write(Some(service)) };
            frequency
        };
        #[cfg(target_arch = "x86_64")]
        let ticks_per_second = uefi_fixture::q35::tsc_frequency();
        #[cfg(target_arch = "x86_64")]
        x86_stop::prepare(uefi_fixture::q35::local_window(boot).physical());
        assert!(ticks_per_second != 0);
        let ram = WINDOW.inspect(boot);
        let base = ram.start().get() as usize;
        let stable = base + TABLES * PAGE;
        let user_pages = stable + TABLES * PAGE;

        let direct = extent(
            ram.end().get() - runtime::DIRECT_PAGES * PAGE as u64,
            ram.end().get(),
        );
        let allocator = extent((user_pages + 4 * PAGE) as u64, direct.start().get());
        let arguments = (direct.start().get() as usize - 8 * PAGE) & !(4 * PAGE - 1);
        let proof = unused(direct);
        let mut supplied = [None];
        let regions = boot
            .regions(ByteLength::new(PAGE as u64), Some(&proof), &mut supplied)
            .unwrap();
        let region = regions.entries().next().unwrap();
        assert_eq!(region.physical, direct);
        let delayed = runtime::Direct {
            region,
            evidence: proof,
        };

        let table_range = extent(base as u64, user_pages as u64);
        let loaded = boot.image();

        #[cfg(target_arch = "x86_64")]
        let base = 1u64 << 39;
        #[cfg(target_arch = "aarch64")]
        let base = 0xffff_0000_0000_0000u64;
        let slot_base = base + 0x40000;
        #[cfg(target_arch = "x86_64")]
        let inherited = Pages::new(0, 1 << 39).unwrap();
        #[cfg(target_arch = "aarch64")]
        let inherited = Pages::new(0, 1 << 48).unwrap();
        let retained = [
            Pages::new(table_range.start().get(), table_range.end().get().into()).unwrap(),
            Pages::new(allocator.start().get(), arguments as u128).unwrap(),
            Pages::new(
                loaded.start().get(),
                loaded.end().get().next_multiple_of(PAGE as u64).into(),
            )
            .unwrap(),
        ];
        #[cfg(target_arch = "x86_64")]
        let devices = {
            use metal::memory::mmu::internal::layout::Device;
            static mut DEVICES: MaybeUninit<[Device; 1]> = MaybeUninit::uninit();
            let address = x86_stop::apic() as u64;
            unsafe {
                (&mut *(&raw mut DEVICES)).write([Device {
                    physical: Pages::new(address, (address + PAGE as u64).into()).unwrap(),
                    alignment: PAGE as u64,
                }])
            }
        };
        #[cfg(target_arch = "aarch64")]
        let devices = &[];
        let geometry = unsafe {
            runtime::geometry(
                [boot.processor(), peer],
                slot_base,
                Pages::new(runtime::PRIVATE, (runtime::PRIVATE + 0x40000).into()).unwrap(),
                retained,
                inherited,
                Pages::new(direct.start().get(), direct.end().get().into()).unwrap(),
                Pages::new(arguments as u64, (arguments + 8 * PAGE) as u128).unwrap(),
                &[],
                devices,
            )
        };
        let protected = geometry.protected;

        (
            Self {
                startup,
                ticks_per_second,
                ram,
                delayed,
                protected,
            },
            geometry,
        )
    }

    fn install(
        self,
        boot: &Boot<'_>,
        major: metal::processor::treaty::Major,
        cage: CageOwner,
        successor: boot::Successor<Self>,
    ) -> ! {
        let Self {
            mut startup,
            ticks_per_second,
            ram,
            delayed,
            protected,
        } = self;
        let peer = uefi_fixture::target();
        runtime::check(protected);
        let base = ram.start().get() as usize;
        let stable = base + TABLES * PAGE;
        let user_pages = stable + TABLES * PAGE;

        let direct = extent(
            ram.end().get() - runtime::DIRECT_PAGES * PAGE as u64,
            ram.end().get(),
        );
        let allocator = extent((user_pages + 4 * PAGE) as u64, direct.start().get());
        let original = extent(base as u64, stable as u64);
        let table_range = extent(base as u64, user_pages as u64);
        let stack = boot
            .exclusions()
            .entries()
            .find(|e| e.occupant == Occupant::MajorStack)
            .unwrap()
            .physical;
        let evidence = unused(original);
        let mut regions = [None];
        let region = boot
            .regions(ByteLength::new(PAGE as u64), Some(&evidence), &mut regions)
            .unwrap()
            .entries()
            .next()
            .unwrap();
        assert_eq!(region.physical, original);
        let loaded = boot.image();
        let early = boot
            .exclusions()
            .entries()
            .find(|e| e.occupant == Occupant::TrapStack)
            .unwrap()
            .physical;
        let guards = [stack, early].map(|s| {
            let start = s.start().get() as usize;
            assert!(start.is_multiple_of(PAGE));
            start.checked_sub(PAGE).unwrap()
        });
        let image = Pe {
            guards: Some(guards),
            start: loaded.start().get() as usize,
            bytes: unsafe {
                slice::from_raw_parts(
                    ptr::with_exposed_provenance(loaded.start().get() as usize),
                    loaded.length().get() as usize,
                )
            },
        };
        let machine = native::Machine::current(boot.processor(), &image);
        unsafe {
            ptr::with_exposed_provenance_mut::<u8>(base).write_bytes(0, (2 * TABLES + 4) * PAGE);
            user::install(user_pages);
            #[cfg(target_arch = "aarch64")]
            {
                let code = user_pages + 2 * PAGE;
                let bytes = native::code();
                assert!(bytes.len() <= PAGE);
                ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    ptr::with_exposed_provenance_mut(code),
                    bytes.len(),
                );
                native::place_lower_switch(code);
            }
        }
        let arguments = protected.start() as usize;
        let stable_ram = extent(allocator.start().get(), protected.start());
        let (early_lower, early_upper) =
            prepare_map(&machine, &image, base, table_range, stable_ram);
        let (lower, upper) = prepare_map(&machine, &image, stable, table_range, stable_ram);
        let format = owned_format(boot.processor(), machine.high());
        let evidence = unused(allocator);
        let budget = runtime::plan().budget(format).unwrap();
        assert_eq!(budget.levels(), &[1, 1, 1, 1], "one funded upper path");
        let mut tree = unsafe {
            paid::Tree::prepare_with_delayed(
                boot,
                allocator,
                &evidence,
                format,
                28,
                &[region, delayed.region],
            )
        };
        install_tree(&mut tree, format, user_pages + 2 * PAGE, allocator.start());
        let [_, _, _, root] = tree.nodes;
        let final_root = root.store.material(root.id).unwrap().1.start().get() as usize;

        static mut CELLS: pend::Storage<limen_server::basis::cell::CellPermit> =
            pend::Storage::new();
        let start = allocator.start().get();
        let sources = unsafe {
            (&mut *(&raw mut CELLS)).fund(
                tree.allowance,
                extent(start + 20 * PAGE as u64, start + 22 * PAGE as u64),
                mapped,
            )
        };
        let cells = runtime::prepare(tree.allowance, sources.pend, arguments as u64, mapped);
        let processor = boot.processor();
        unsafe {
            machine.install_roots(early_lower, early_upper);
            assert_eq!(live_roots(), (early_lower, early_upper));
            machine.install_roots(lower, upper);
        }
        let (home, pool) = install_nest(
            processor,
            format,
            upper,
            root,
            cage,
            tree.allowance,
            allocator.start(),
        );
        assert_eq!(live_roots().1, final_root);
        let binding = home.custody.execution_binding();
        let permit = home.permit;
        use limen_treaty::model::{NestAddress, NestRange};
        let writer = runtime::WRITER;
        let span = home
            .custody
            .reserve_span(
                NestRange::new(
                    NestAddress::new(writer),
                    NestAddress::new(writer + 2 * PAGE as u64),
                )
                .unwrap(),
            )
            .unwrap();
        let writing = unsafe { cells.open(&mut home.custody, span, writer as usize) };
        let user = user_root(
            &mut tree,
            processor,
            home,
            pool,
            user_pages,
            allocator.start(),
            arguments,
            false,
        );
        let funding = unsafe { runtime::input(tree.allowance, delayed) };
        unsafe {
            (&raw mut ACTIVE).write(live_roots());
            (&raw mut RETIRING).write(Some(OldTables {
                region,
                root: early_lower,
                stack,
                owner: tree,
                format,
            }));
        }
        unsafe { runtime::install() };
        let installed =
            unsafe { scenario::installed(binding, permit, user, funding, ticks_per_second) };
        let buffer = unsafe {
            slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut(writer as usize), 2 * PAGE)
        };
        let close = || {
            let loader = unsafe { writing.close(&mut home.custody) };
            unsafe {
                (&raw mut INPUTS).write(Some(Inputs {
                    home,
                    processor,
                    pool,
                    pages: user_pages,
                    backing: allocator.start(),
                    loader,
                }))
            };
        };
        let wake = |minor: &'static Minor, id, entry, argument| {
            assert_eq!(id, peer);
            match unsafe { minor.start(peer, entry, argument, &mut startup) } {
                Ok(()) => {}
                Err(metal::processor::treaty::StartError::Unconfirmed(_)) => {
                    return boot::Delivery::Unknown;
                }
                Err(_) => return boot::Delivery::Refused,
            }
            wait(ticks_per_second, || MINOR.ready());
            uefi_fixture::inspect_started(&startup, peer);
            boot::Delivery::Accepted
        };
        unsafe { successor.installed(major, installed, buffer, close, wake) }
    }
}

fn unused(range: PhysicalRange) -> Retirement {
    let mut evidence = Retirement::new(range);
    unsafe {
        evidence.record(Condition::NoEarlyBorrow);
        evidence.record(Condition::NoOldTranslationUse);
        evidence.record(Condition::DevicesIsolated);
    }
    evidence
}

#[cfg(target_arch = "aarch64")]
fn owned_format(_: usize, high: native::Format) -> InternalFormat {
    metal_aarch64::mmu::format::internal(high)
}

#[cfg(target_arch = "x86_64")]
fn owned_format(processor: usize, _: native::Format) -> InternalFormat {
    let (_, format) =
        unsafe { metal::memory::mmu::internal::x86_64::installation::admit_user_root(processor) }
            .unwrap();
    metal_x86_64::mmu::format::internal(format)
}

fn install_tree(
    tree: &mut paid::Tree,
    format: InternalFormat,
    switch: usize,
    backing: PhysicalAddress,
) {
    use metal::{memory::mmu::internal::layout::Path, model::InternalAddress};
    let [leaf, _, _, _] = tree.nodes;
    let path = Path::new(
        format,
        InternalAddress::new(runtime::plan().slots().start()),
    )
    .unwrap();
    let index = |address| {
        let next = Path::new(format, address).unwrap();
        assert_eq!(next.base(0), path.base(0));
        next.indices()[0]
    };
    runtime::plan()
        .populate(format, |va, pa, access, memory| {
            let index = index(va);
            unsafe { map_leaf(leaf.store, leaf.id, index, pa, access, memory, Fast) }
        })
        .unwrap();
    // Only prepay the missing ancestors of the private writer and the
    // guarded Kernel stack. On Arm this private interval is already in
    // the retained supervisor upper path. On x86 it is a separate PML4
    // slot, never included in either User loan.
    let private = Path::new(format, InternalAddress::new(runtime::WRITER)).unwrap();
    let missing = (0..path.indices().len())
        .take_while(|&level| private.base(level) != path.base(level))
        .count();
    let mut extra = [None; 3];
    for (level, slot) in extra[..missing].iter_mut().enumerate() {
        let start = backing.get() + ((22 + level) * PAGE) as u64;
        let node = unsafe { tree.prepare_node(format, level, extent(start, start + PAGE as u64)) };
        *slot = Some((private.base(level).unwrap(), node.store, node.id));
    }
    #[cfg(target_arch = "x86_64")]
    let _ = switch;
    #[cfg(target_arch = "aarch64")]
    for (i, access) in [(0, LeafAccess::ReadExecute), (2, LeafAccess::ReadWrite)] {
        let pa = PhysicalAddress::new((switch + usize::from(i != 0) * PAGE) as u64);
        unsafe { map_leaf(leaf.store, leaf.id, i, pa, access, Memory::Normal, Fast) }.unwrap();
    }
    let root = metal::memory::mmu::internal::layout::link(
        format,
        tree.nodes
            .iter()
            .enumerate()
            .map(|(level, node)| (path.base(level).unwrap(), node.store, node.id))
            .chain(extra.into_iter().flatten()),
        Fast,
    )
    .unwrap();
    assert_eq!(root, tree.nodes.last().unwrap().id);
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        (tree.nodes.len() + missing) as u64 * PAGE as u64
    );
}

fn install_nest(
    processor: usize,
    format: InternalFormat,
    previous: usize,
    root: paid::Node,
    cage: limen_server::basis::cage::CageOwner,
    allowance: &limen_server::utils::allocator::treaty::Allowance,
    backing: PhysicalAddress,
) -> (
    &'static mut boot::KernelRoot,
    &'static limen_server::basis::pend::PendPool<DeckPermit>,
) {
    static mut CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
    #[cfg(target_arch = "aarch64")]
    let (control, confirmed) = unsafe {
        metal::memory::mmu::internal::aarch64::installation::admit_boot_upper(
            processor,
            metal::memory::mmu::internal::aarch64::context::Controls::current(),
        )
    }
    .unwrap();
    #[cfg(target_arch = "x86_64")]
    let (control, confirmed) =
        unsafe { metal::memory::mmu::internal::x86_64::installation::admit_user_root(processor) }
            .unwrap();
    assert_eq!(
        control.current().unwrap().root().unwrap().get() as usize,
        previous
    );
    assert_eq!(format, {
        #[cfg(target_arch = "aarch64")]
        {
            metal_aarch64::mmu::format::internal(confirmed)
        }
        #[cfg(target_arch = "x86_64")]
        {
            metal_x86_64::mmu::format::internal(confirmed)
        }
    });
    let control = unsafe { (&mut *(&raw mut CONTROL)).write(control) };
    #[cfg(target_arch = "x86_64")]
    let usage = unsafe {
        Usage::prepare_shared(
            root.store,
            root.id,
            control,
            ptr::NonNull::new(ptr::with_exposed_provenance_mut(previous)).unwrap(),
            0,
            Fast,
        )
    };
    #[cfg(target_arch = "aarch64")]
    let usage = unsafe { Usage::prepare(root.store, root.id, control, Fast) };
    let mut usage = usage.unwrap();
    unsafe {
        usage.retain_layout(runtime::plan()).unwrap();
        usage.install().unwrap()
    };

    static CLOSE: NestClose = NestClose::new();
    static mut RECORDS: pend::Storage<DeckPermit> = pend::Storage::new();
    static mut STORAGE: boot::KernelStorage<2, 2, 2, 2> = boot::KernelStorage::new();
    static mut ROOT: MaybeUninit<(boot::KernelRoot, CageOwner, pend::Funding<DeckPermit>)> =
        MaybeUninit::uninit();
    use limen_server::{basis::nest::Qualification, cross::custody::internal::Source};
    static QUALIFICATION: Qualification = Qualification::new();
    static SOURCE: Source = Source::new(&QUALIFICATION);
    let mut candidate = unsafe { (&mut *(&raw mut STORAGE)).prepare(&CLOSE) }.unwrap();
    // This is the as-yet-unpublished permanent owner. Its stock was
    // established before the original construction root became active.
    let start = backing.get();
    let records = unsafe {
        (&mut *(&raw mut RECORDS)).fund(
            allowance,
            extent(start + 10 * PAGE as u64, start + 12 * PAGE as u64),
            mapped,
        )
    };
    let mut usage = Some(usage);
    let installed = candidate
        .publish(&mut usage, &SOURCE, &cage, records.pend, Fast)
        .ok()
        .unwrap();
    let (installed, _, groups) =
        unsafe { (&mut *(&raw mut ROOT)).write((installed, cage, records)) };
    (installed, groups.pend)
}

#[inline(never)]
fn user_root(
    tree: &mut paid::Tree,
    processor: usize,
    home: &boot::KernelRoot,
    pool: &'static limen_server::basis::pend::PendPool<DeckPermit>,
    pages: usize,
    backing: PhysicalAddress,
    arguments: usize,
    next: bool,
) -> &'static mut boot::KernelRoot {
    static mut FIRST: boot::UserStorage = boot::UserStorage::new();
    static mut SECOND: boot::UserStorage = boot::UserStorage::new();
    let storage = if next {
        unsafe { &mut *(&raw mut SECOND) }
    } else {
        unsafe { &mut *(&raw mut FIRST) }
    };
    let mut leaves = user::leaves(pages);
    leaves[2].1 = arguments;
    leaves[3].1 = arguments + PAGE;
    if next {
        leaves[1].1 = arguments + PAGE;
    }
    let leaves = &leaves[..if next { 3 } else { 4 }];
    #[cfg(target_arch = "x86_64")]
    let (control, profile) =
        unsafe { metal::memory::mmu::internal::x86_64::installation::admit_user_root(processor) }
            .unwrap();
    #[cfg(target_arch = "aarch64")]
    let (control, profile) = unsafe {
        metal::memory::mmu::internal::aarch64::installation::admit_boot_lower(
            processor,
            metal::memory::mmu::internal::aarch64::context::Controls::current(),
            native::HIGH + native::LOWER_SWITCH,
            native::HIGH + 3 * PAGE - 32,
            native::VECTOR,
        )
    }
    .unwrap();
    #[cfg(target_arch = "x86_64")]
    let format = metal_x86_64::mmu::format::internal(profile);
    #[cfg(target_arch = "aarch64")]
    let format = native::internal(profile);
    let (table, id) = unsafe {
        boot::user_tree::<4>(format, leaves, |level, _| {
            let pa = backing.get() + ((12 + 4 * usize::from(next) + level) * PAGE) as u64;
            let node = tree.prepare_node(format, level, extent(pa, pa + PAGE as u64));
            (node.store, node.id)
        })
    };
    unsafe {
        let attempt = storage
            .prepare(control, |control| {
                #[cfg(target_arch = "aarch64")]
                {
                    let _ = home;
                    let lower = live_roots().0;
                    boot::Resident::prepare_boot_lower(
                        table,
                        id,
                        control,
                        ptr::NonNull::new(ptr::with_exposed_provenance_mut(lower)).unwrap(),
                        Fast,
                    )
                    .unwrap()
                }
                #[cfg(target_arch = "x86_64")]
                {
                    let mut usage = home
                        .custody
                        .prepare_successor(table, id, control, Fast)
                        .unwrap();
                    runtime::retain(&mut usage, next);
                    for address in [0, 1 << 39] {
                        home.custody
                            .lend_prefix(
                                &mut usage,
                                metal::model::InternalAddress::new(address),
                                Fast,
                            )
                            .unwrap();
                    }
                    usage
                }
            })
            .unwrap();
        runtime::publish(attempt, pool, next)
    }
}

struct Inputs {
    home: &'static mut boot::KernelRoot,
    processor: usize,
    pool: &'static limen_server::basis::pend::PendPool<DeckPermit>,
    pages: usize,
    backing: PhysicalAddress,
    loader: runtime::Loader,
}
static mut INPUTS: Option<Inputs> = None;
static mut RETAINED: MaybeUninit<paid::Tree> = MaybeUninit::uninit();

#[inline(never)]
fn load() -> (
    &'static mut boot::KernelRoot,
    metal::processor::treaty::user::Image,
) {
    let Inputs {
        home,
        processor,
        pool,
        pages,
        backing,
        loader,
    } = unsafe { (&mut *(&raw mut INPUTS)).take().unwrap() };
    let tree = unsafe { (&mut *(&raw mut RETAINED)).assume_init_mut() };
    let base = unsafe { loader.fill(&mut home.custody, tree.allowance) };
    let root = user_root(tree, processor, home, pool, pages, backing, base, true);
    let mut image = user::image();
    image.argument_count = 1;
    image.readonly.1 = image.arguments + PAGE;
    runtime::retain_home(&mut home.custody);
    (root, image)
}

fn check_context() {
    let active = unsafe { (&raw const ACTIVE).read() };
    assert_eq!(live_roots(), active);
}

fn live_roots() -> (usize, usize) {
    #[cfg(target_arch = "aarch64")]
    {
        let controls =
            unsafe { metal::memory::mmu::internal::aarch64::context::Controls::current() };
        (controls.ttbr0 as usize, controls.ttbr1 as usize)
    }
    #[cfg(target_arch = "x86_64")]
    {
        let controls =
            unsafe { metal::memory::mmu::internal::x86_64::context::Controls::current() };
        (controls.cr3, controls.cr3)
    }
}

fn retire(runtime: &Departure) {
    let OldTables {
        region,
        root,
        stack,
        mut owner,
        format,
    } = unsafe { (&mut *(&raw mut RETIRING)).take().unwrap() };
    let mut stack_evidence = Retirement::new(stack);
    assert!(runtime.record_stack_departure(&mut stack_evidence));
    let mut retirement = Retirement::new(region.physical);
    let source = owner.allowance.source();
    let (lower, upper) = live_roots();
    for installed in [lower, upper] {
        assert!(
            !region
                .physical
                .overlaps(extent(installed as u64, (installed + PAGE) as u64))
        );
    }
    unsafe {
        retirement.record(Condition::NoEarlyBorrow);
        assert!(retirement.grant(source, region).is_err());
        // Both native switches completed before the permanent dispatcher.
        // The two construction trees have disjoint descendants, neither is
        // a restore target of the installed Nest, and the AP used firmware.
        retirement.record(Condition::TranslationRetired);
        assert!(retirement.grant(source, region).is_err());
        retirement.record(Condition::DevicesIsolated);
    }
    let mut grant = unsafe { retirement.grant(source, region) }.unwrap();
    let id = grant.admit(Fast).unwrap();
    assert_eq!(grant.admit(Fast), Ok(id));
    assert!(
        source
            .regions()
            .filter(|(_, r)| r.physical.overlaps(region.physical))
            .eq([(id, region)])
    );
    let physical = extent(root as u64, (root + PAGE) as u64);
    let node = unsafe { owner.prepare_node(format, 3, physical) };
    assert_eq!(node.store.material(node.id).unwrap().1, physical);
    unsafe { (&mut *(&raw mut RETAINED)).write(owner) };
    let _fresh = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }
        .ok()
        .unwrap();
    write(
        "PASS Retirement: original UEFI construction tables admitted once and old root reissued on the permanent stack\n",
    );
}

#[cfg(target_arch = "aarch64")]
fn stop() -> ! {
    unsafe { (&raw const PSCI).read().unwrap().stop_current() }.unwrap()
}

#[cfg(target_arch = "aarch64")]
fn stopped() -> bool {
    let service = unsafe { (&raw const PSCI).read().unwrap() };
    unsafe {
        service
            .verify_affinity(uefi_fixture::target(), false)
            .is_ok()
    }
}

#[cfg(target_arch = "x86_64")]
fn stop() -> ! {
    x86_stop::park()
}

#[cfg(target_arch = "x86_64")]
fn stopped() -> bool {
    x86_stop::observed(uefi_fixture::target())
}

#[cfg(target_arch = "aarch64")]
fn time() -> u64 {
    let ticks: u64;
    unsafe {
        asm!("mrs {}, cntpct_el0", out(reg) ticks, options(nomem, nostack));
    }
    ticks
}

#[cfg(target_arch = "x86_64")]
fn time() -> u64 {
    uefi_fixture::q35::tsc()
}

fn wait(ticks: u64, mut ready: impl FnMut() -> bool) {
    let start = time();
    while !ready() {
        assert!(time().wrapping_sub(start) < ticks * 10);
        core::hint::spin_loop();
    }
}
