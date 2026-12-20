//! Real UEFI startup, independent boot-root retirement and Provider handoff.

#[path = "../../../material/memory.rs"]
mod memory;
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

use metal::memory::mmu::internal::layout::Pages;
use metal::model::{ByteLength, PhysicalRange};
use metal_platform::qemu::machine::ProcessorMasking;
use {
    limen_server::{
        basis::mapping::{DeckPermit, NestClose},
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
        processor::treaty::{LaunchRecord, ProcessorLocalStorage, RuntimeTrap},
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
fn minor(i: usize) -> &'static LaunchRecord {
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
static MINOR: LaunchRecord = unsafe { LaunchRecord::mapped(runtime::PEER_DISPATCHER, &LOCAL) };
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
    owner: boot::Tables<4>,
    recycle: (
        limen_server::basis::pend::initial::Handle,
        &'static mut boot::TableStorage<4>,
    ),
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
    region: RegionDescription,
}
unsafe impl boot::Platform<4> for Machine {
    unsafe fn install_minor(processor: usize) {
        uefi_fixture::check_minor(&MINOR, processor);
        check_context();
        assert_eq!(MINOR.stack_range().start, runtime::addresses()[1]);
        unsafe { runtime::install() };
    }
    fn retire(departure: Departure) {
        retire(&departure)
    }
    unsafe fn reserve(boot: &Boot<'_>) -> (Self, boot::Geometry, boot::Memory<4>) {
        let view = uefi_fixture::check_handoff(boot, None);
        // The launch SP is virtual. Qualify the original physical backing here
        // and check the exact translated SP again on the entering processor.
        let backing = SECONDARY.dispatcher.range();
        assert!(
            boot.image()
                .covers(extent(backing.start as u64, backing.end as u64))
        );
        let major_stack = boot.stack_range();
        boot::observer::record_boot_stack(major_stack.clone());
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
        let slot_base = base + runtime::SHARED_OFFSET;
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
        let original = extent(ram.start().get(), stable as u64);
        let evidence = unused(original);
        let mut regions = [None];
        let region = boot
            .regions(ByteLength::new(PAGE as u64), Some(&evidence), &mut regions)
            .unwrap()
            .entries()
            .next()
            .unwrap();
        assert_eq!(region.physical, original);
        static mut RECORDS: [boot::TableStorage<4>; 22] = [const { boot::TableStorage::new() }; 22];
        static mut DELAYED: MaybeUninit<[RegionDescription; 2]> = MaybeUninit::uninit();
        static mut REGIONS: [Option<RegionDescription>; 1] = [None];
        static CLOSE: NestClose = NestClose::new();
        let at = |i: u64| allocator.start().get() + i * PAGE as u64;
        let memory = boot::Memory {
            early: unused(allocator),
            delayed: unsafe { (&mut *(&raw mut DELAYED)).write([region, delayed.region]) },
            regions: unsafe { &mut *(&raw mut REGIONS) },
            metadata: extent(at(0), at(8)),
            tables: extent(at(8), at(30)),
            decks: extent(at(30), at(32)),
            cells: extent(at(32), at(34)),
            capacity: boot::Capacity {
                roots: 8,
                allocations: 32,
                edits: 64,
                bytes: 32 * PAGE as u64,
            },
            slots: unsafe { &mut *(&raw mut RECORDS) },
            mapped,
            close: &CLOSE,
        };

        (
            Self {
                startup,
                ticks_per_second,
                ram,
                delayed,
                protected,
                region,
            },
            geometry,
            memory,
        )
    }
}
impl Machine {
    pub(crate) fn enter(
        self,
        boot: &Boot<'_>,
        mut tree: boot::Tables<4>,
        mut successor: boot::Successor<Self, 4>,
        major: metal::processor::treaty::InitialEntry,
    ) -> ! {
        let Self {
            mut startup,
            ticks_per_second,
            ram,
            delayed,
            protected,
            region,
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
        static mut RETURN: boot::Reclaimed<4> = boot::Reclaimed::new();
        let recycle =
            unsafe { (&mut *(&raw mut RETURN)).reserve(tree.allowance, original) }.unwrap();
        let root = install_tree(&mut tree, format, user_pages + 2 * PAGE);
        let final_root = root.0.material(root.1).unwrap().1.start().get() as usize;

        let cells = runtime::prepare(tree.allowance, successor.cells(), arguments as u64, mapped);
        let processor = boot.processor();
        unsafe {
            machine.install_roots(early_lower, early_upper);
            assert_eq!(live_roots(), (early_lower, early_upper));
            machine.install_roots(lower, upper);
        }
        let usage = prepare_control(processor, format, upper, root);
        let home = unsafe { successor.activate(usage) };
        let pool = successor.decks();
        assert_eq!(live_roots().1, final_root);
        use limen_treaty::model::{NestAddress, NestRange};
        let writer = runtime::WRITER;
        let span = home
            .reserve_span(
                NestRange::new(
                    NestAddress::new(writer),
                    NestAddress::new(writer + 2 * PAGE as u64),
                )
                .unwrap(),
            )
            .unwrap();
        let writing = unsafe { cells.open(home, span, writer as usize) };
        let user = user_root(
            &mut tree, processor, home, pool, user_pages, arguments, false,
        );
        let funding = unsafe { runtime::input(tree.allowance, delayed) };
        unsafe {
            (&raw mut ACTIVE).write(live_roots());
            (&raw mut RETIRING).write(Some(OldTables {
                region,
                root: early_lower,
                stack,
                owner: tree,
                recycle,
                format,
            }));
        }
        unsafe { runtime::install() };
        let installed = unsafe { scenario::workload(user, funding, ticks_per_second) };
        let buffer = unsafe {
            slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut(writer as usize), 2 * PAGE)
        };
        let close = || {
            let loader = unsafe { writing.close(home) };
            unsafe {
                (&raw mut INPUTS).write(Some(Inputs {
                    home,
                    processor,
                    pool,
                    pages: user_pages,

                    loader,
                }))
            };
        };
        let wake = |minor: &'static LaunchRecord, id, entry, argument| {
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

fn install_tree(tree: &mut boot::Tables<4>, format: InternalFormat, switch: usize) -> boot::Node {
    use metal::model::InternalAddress;
    let before = tree.allowance.balance().unwrap().occupied().get();
    let plan = runtime::plan();
    let budget = plan.budget(format).unwrap();
    assert!(budget.levels()[0] >= 2);
    let mut directory = boot::Tree::<12>::new(format);
    #[cfg(target_arch = "x86_64")]
    let bridge = {
        let _ = switch;
        []
    };
    #[cfg(target_arch = "aarch64")]
    let bridge = [
        (native::HIGH, switch, LeafAccess::ReadExecute),
        (
            native::HIGH + 2 * PAGE,
            switch + PAGE,
            LeafAccess::ReadWrite,
        ),
    ]
    .map(
        |(va, pa, access)| metal::memory::mmu::internal::layout::Mapping {
            virtual_pages: Pages::new(va as u64, (va + PAGE) as u128).unwrap(),
            physical: pa as u64,
            access,
            memory: Memory::Normal,
        },
    );
    unsafe {
        tree.kernel(
            &mut directory,
            &[InternalAddress::new(runtime::WRITER)],
            &bridge,
            10,
        )
    }
    .ok()
    .unwrap();
    assert!(directory.count() as u64 >= budget.nodes());
    let root = directory.finish().unwrap();
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        before + directory.count() as u64 * PAGE as u64
    );
    root
}

fn prepare_control(
    processor: usize,
    format: InternalFormat,
    previous: usize,
    root: boot::Node,
) -> boot::Resident {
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
            root.0,
            root.1,
            control,
            ptr::NonNull::new(ptr::with_exposed_provenance_mut(previous)).unwrap(),
            0,
            Fast,
        )
    };
    #[cfg(target_arch = "aarch64")]
    let usage = unsafe { Usage::prepare(root.0, root.1, control, Fast) };
    usage.unwrap()
}

type Home = limen_server::cross::custody::internal::Custody<'static, 'static>;
#[inline(never)]
fn user_root(
    tree: &mut boot::Tables<4>,
    processor: usize,
    home: &Home,
    pool: &'static limen_server::basis::pend::PendPool<DeckPermit>,
    pages: usize,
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
    let (table, id) = unsafe { tree.user(&mut boot::Tree::<5>::new(format), leaves) }
        .ok()
        .unwrap();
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
                    let mut usage = home.prepare_successor(table, id, control, Fast).unwrap();
                    runtime::retain(&mut usage, next);
                    for address in [0, 1 << 39] {
                        home.lend_prefix(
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
    home: &'static mut Home,
    processor: usize,
    pool: &'static limen_server::basis::pend::PendPool<DeckPermit>,
    pages: usize,
    loader: runtime::Loader,
}
static mut INPUTS: Option<Inputs> = None;
static mut RETAINED: MaybeUninit<boot::Tables<4>> = MaybeUninit::uninit();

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
        loader,
    } = unsafe { (&mut *(&raw mut INPUTS)).take().unwrap() };
    let tree = unsafe { (&mut *(&raw mut RETAINED)).assume_init_mut() };
    let base = unsafe { loader.fill(home, tree.allowance) };
    let root = user_root(tree, processor, home, pool, pages, base, true);
    let mut image = user::image();
    image.argument_count = 1;
    image.readonly.1 = image.arguments + PAGE;
    runtime::retain_home(home);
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
        owner,
        recycle,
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
    let (handle, slot) = recycle;
    let node = unsafe { slot.issue(handle, format, 3, physical, mapped) }
        .ok()
        .unwrap();
    assert_eq!(node.0.material(node.1).unwrap().1, physical);
    unsafe { (&mut *(&raw mut RETAINED)).write(owner) };
    let _fresh = unsafe { QualifiedRoot::prepare(node.0, node.1, Fast) }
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
