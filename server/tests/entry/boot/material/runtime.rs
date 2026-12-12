//! Actual image backing is packed without any virtual guard or stride padding.
use super::COUNT;
use core::{
    alloc::Layout,
    cell::UnsafeCell,
    mem::MaybeUninit,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
use metal::{
    memory::mmu::internal::{
        PAGE_BYTES,
        layout::{Input, Material, Pages, Plan, Processor, Stack as Backing, WIDTH},
    },
    processor::treaty::{Dispatchers, ProcessorId, RuntimeTrap, Stack, stack},
};

const PAGE: usize = PAGE_BYTES as usize;
#[cfg(target_arch = "x86_64")]
const ROOT_BASE: usize = 1 << 39;
#[cfg(target_arch = "aarch64")]
const ROOT_BASE: usize = 0xffff_0000_0000_0000;
#[cfg(target_arch = "riscv64")]
const ROOT_BASE: usize = super::super::STABLE;
#[cfg(target_arch = "x86_64")]
pub(super) const PRIVATE: u64 = 3 << 39;
#[cfg(target_arch = "aarch64")]
pub(super) const PRIVATE: u64 = ROOT_BASE as u64;
#[cfg(not(target_arch = "riscv64"))]
pub(super) const WRITER: u64 = PRIVATE + 0x10000;
pub(super) const PEER_MINOR: usize = ROOT_BASE + 3 * WIDTH as usize + 2 * PAGE;

#[repr(C, align(4096))]
struct Header(AtomicUsize);
#[repr(C, align(4096))]
pub(super) struct Storage {
    header: Header,
    pub(super) minor: Stack<{ stack::MINOR }>,
    panic: UnsafeCell<Stack<{ stack::PANIC }>>,
    trap: RuntimeTrap,
}

// The sole major builds the inactive root and assigns each native stack
// once before releasing the corresponding dispatcher.
unsafe impl Sync for Storage {}
impl Storage {
    pub(super) const fn new(trap: RuntimeTrap) -> Self {
        Self {
            header: Header(AtomicUsize::new(0)),
            minor: Stack::new(),
            panic: UnsafeCell::new(Stack::new()),
            trap,
        }
    }

    fn processor(&'static self, identity: usize) -> Processor<'static> {
        self.header.0.store(identity, Ordering::Release);
        let stack = |physical: usize, tail: usize| Backing {
            physical: physical as u64,
            alignment: PAGE_BYTES,
            tail: Layout::from_size_align(tail, align_of::<usize>()).unwrap(),
        };
        Processor {
            id: ProcessorId::new(identity),
            header: Material {
                physical: ptr::from_ref(&self.header).expose_provenance() as u64,
                layout: Layout::new::<Header>(),
                guard: false,
            },
            minor: stack(ptr::from_ref(&self.minor).expose_provenance(), 0),
            trap: stack(
                ptr::from_ref(&self.trap).expose_provenance(),
                size_of::<RuntimeTrap>() - stack::TRAP,
            ),
            panic: stack(self.panic.get().expose_provenance(), 0),
            native: &[],
        }
    }
}

static mut PROCESSORS: MaybeUninit<[Processor<'static>; COUNT]> = MaybeUninit::uninit();
static mut PLAN: MaybeUninit<Plan<'static>> = MaybeUninit::uninit();

/// Called once during initial construction, before any root loan.
pub(crate) unsafe fn geometry(
    ids: [usize; COUNT],
    base: u64,
    private: Pages,
    retained: [Pages; 3],
    inherited: Pages,
    direct: Pages,
    protected: Pages,
    fixed: &'static [metal::memory::mmu::internal::layout::Mapping],
    devices: &'static [metal::memory::mmu::internal::layout::Device],
) -> limen_server::entry::boot::Geometry {
    static mut RETAINED: MaybeUninit<[Pages; 3]> = MaybeUninit::uninit();
    let retained = unsafe { (&mut *(&raw mut RETAINED)).write(retained) };
    let processors = unsafe {
        (&mut *(&raw mut PROCESSORS)).write(core::array::from_fn(|i| {
            super::storage(i).processor(ids[i])
        }))
    };
    static mut RESERVED: MaybeUninit<[Pages; 1]> = MaybeUninit::uninit();
    static mut RAM: MaybeUninit<[Pages; 1]> = MaybeUninit::uninit();
    let reserved = unsafe { (&mut *(&raw mut RESERVED)).write([inherited]) };
    let ram = unsafe { (&mut *(&raw mut RAM)).write([direct]) };
    let input = Input {
        private,
        shared: Pages::new(base, (base + (COUNT as u64 + 1) * WIDTH).into()).unwrap(),
        reserved,
        fixed,
        ram,
        devices,
        dynamic: PAGE_BYTES,
        boundary: PAGE_BYTES,
        major: ProcessorId::new(ids[0]),
        processors,
    };
    limen_server::entry::boot::Geometry {
        input,
        retained,
        protected,
        position: unsafe { &mut *(&raw mut PLAN) },
    }
}

pub(super) fn processors() -> &'static [Processor<'static>; COUNT] {
    unsafe { (&*(&raw const PROCESSORS)).assume_init_ref() }
}

pub(crate) fn check(protected: Pages) {
    let plan = plan();
    assert!(plan.direct_address(protected.start()).is_none());
    assert!(plan.direct_address((protected.end() - 1) as u64).is_none());
    assert_eq!(plan.dynamic().unwrap().bytes(), PAGE as u128);
    for (i, processor) in processors().iter().enumerate().skip(1) {
        let mut index = 0;
        plan.positions(processor.id, |p| {
            if index == 1 {
                assert_eq!(p.start as usize, PEER_MINOR + (i - 1) * WIDTH as usize);
            }
            index += 1;
        })
        .unwrap();
    }
}

pub(crate) fn plan() -> &'static Plan<'static> {
    unsafe { (&*(&raw const PLAN)).assume_init_ref() }
}

pub(super) fn addresses() -> [usize; 4] {
    let id = metal::processor::treaty::try_current_processor().unwrap();
    let mut addresses = [0; 4];
    let mut index = 0;
    plan()
        .positions(id, |p| {
            addresses[index] = p.start as usize;
            if index != 0 {
                assert_eq!(p.guard.unwrap().bytes(), PAGE as u128);
            }
            index += 1;
        })
        .unwrap();
    assert_eq!(addresses[0], plan().slot(id).unwrap() as usize);
    assert_eq!(
        unsafe { &*ptr::with_exposed_provenance::<Header>(addresses[0]) }
            .0
            .load(Ordering::Acquire),
        id.get()
    );
    addresses
}

/// Called by each processor after confirming its own final controls.
pub(super) unsafe fn install() {
    let address = addresses()[2];
    let trap = unsafe { &*ptr::with_exposed_provenance::<RuntimeTrap>(address) };
    unsafe { trap.install() }.unwrap();
}

pub(super) unsafe fn supply<T>(set: &mut Dispatchers<T, COUNT>) {
    let [_, minor, _, panic] = addresses();
    set.supply::<{ stack::MINOR }>(0, unsafe { &mut *ptr::with_exposed_provenance_mut(minor) })
        .ok()
        .unwrap();
    set.supply_panic(0, unsafe { &mut *ptr::with_exposed_provenance_mut(panic) })
        .ok()
        .unwrap();
    for i in 1..COUNT {
        set.supply_panic(i, unsafe {
            &mut *ptr::with_exposed_provenance_mut(panic + i * WIDTH as usize)
        })
        .ok()
        .unwrap();
    }
}

use limen_server::{
    basis::{
        room::{Admissions, Occupancy, Participants},
        unit::{Stacks, UnitRecord},
    },
    cross::continuation::KernelBinding,
    entry::boot::Launch,
};
pub(super) const JOBS: usize = if COUNT >= 4 { 2 } else { 1 };
const STACKS: usize = JOBS + 2;
const MARK: u8 = 0xa5;
const BYTES: usize = 64 * 1024;
static mut BASES: [usize; STACKS] = [0; STACKS];
static mut BACKING: [Stack<BYTES>; STACKS - 1] = [const { Stack::new() }; STACKS - 1];
static mut POSITIONS: Stacks<STACKS> = Stacks::new();
const FIRST_BYTES: usize = 4 * PAGE;

/// The terminal observer has left all Unit stacks. Inspect touched bytes,
/// including native frame padding, without interpreting them as Rust values.
/// This lower bound is evidence for the tested image only.
pub(super) fn finish() -> ! {
    use core::{arch::asm, fmt::Write};
    if let Some(mut console) = metal::boot::treaty::console() {
        for (index, base) in unsafe { BASES }.into_iter().enumerate() {
            let mut untouched = 0;
            let capacity = if index == 0 { FIRST_BYTES } else { BYTES };
            while untouched < capacity {
                let addr = base + untouched;
                let byte: usize;
                unsafe {
                    #[cfg(target_arch = "riscv64")]
                    asm!("lbu {}, 0({})", out(reg) byte, in(reg) addr, options(readonly,nostack));
                    #[cfg(target_arch = "aarch64")]
                    asm!("ldrb {0:w}, [{1}]", out(reg) byte, in(reg) addr, options(readonly,nostack));
                    #[cfg(target_arch = "x86_64")]
                    asm!("movzx {}, byte ptr [{}]", out(reg) byte, in(reg) addr, options(readonly,nostack));
                }
                if byte != usize::from(MARK) {
                    break;
                }
                untouched += 1;
            }
            assert!(untouched > 0);
            let _ = writeln!(
                console,
                "Unit stack {} touched-depth={} bytes capacity={}",
                index,
                capacity - untouched,
                capacity
            );
        }
    }
    guest::finish()
}

pub(super) unsafe fn material() -> limen_server::entry::boot::Supply<STACKS, 2, { COUNT + 1 }, COUNT>
{
    static mut RECORDS: [UnitRecord<KernelBinding>; STACKS + 1] =
        [const { UnitRecord::EMPTY }; STACKS + 1];
    static mut ADMISSIONS: Admissions<2> = Admissions::new();
    static mut PARTICIPANTS: Participants<{ COUNT + 1 }> = Participants::new();
    static mut LAUNCHES: MaybeUninit<[Launch; COUNT - 1]> = MaybeUninit::uninit();
    let launches = unsafe {
        (&mut *(&raw mut LAUNCHES)).write(core::array::from_fn(|i| {
            Launch::new(processors()[i + 1].id, super::minor(i), true)
        }))
    };

    static mut DISPATCH: Dispatchers<Occupancy, COUNT> = Dispatchers::new();
    let stacks = unsafe { &mut *(&raw mut POSITIONS) };
    for (index, stack) in unsafe { &mut *(&raw mut BACKING) }.iter_mut().enumerate() {
        let index = index + 1;
        // Paint only the actual backing, before handing out its exclusive lease.
        let range = stack.range();
        unsafe {
            ptr::write_bytes(
                ptr::with_exposed_provenance_mut::<u8>(range.start),
                MARK,
                range.len(),
            )
        };
        unsafe { (&mut *(&raw mut BASES))[index] = range.start };
        stacks.supply(index, stack).ok().unwrap();
    }
    let dispatchers = unsafe { &mut *(&raw mut DISPATCH) };
    unsafe { supply(dispatchers) };

    limen_server::entry::boot::Supply {
        stacks,
        dispatchers,
        launches,
        records: unsafe { &mut *(&raw mut RECORDS) },
        admissions: unsafe { &mut *(&raw mut ADMISSIONS) },
        participants: unsafe { &mut *(&raw mut PARTICIPANTS) },
    }
}

use limen_server::{
    entry::boot::Retirement,
    utils::allocator::treaty::{Allowance, RegionDescription},
};
use metal::{memory::access::treaty::ram::MappedRange, model::PhysicalRange};

pub(crate) const DIRECT_PAGES: u64 = if JOBS > 1 { 5 } else { 4 };
pub(crate) struct Direct {
    pub(crate) region: RegionDescription,
    pub(crate) evidence: Retirement,
}

/// The original installed Usage owns Direct for the rest of the image.
/// Metadata is taken only after its allocator has issued the exact page.
unsafe fn mapped(physical: PhysicalRange) -> MappedRange<'static> {
    let address = plan().direct_range(physical).unwrap();
    let len = physical.length().as_usize().unwrap();
    assert_eq!(
        plan().direct_address(physical.end().get() - 1),
        Some(address + len as u64 - 1)
    );
    let bytes = unsafe {
        core::slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut(address as usize), len)
    };
    unsafe { MappedRange::new(physical, bytes) }.unwrap()
}

/// Choose actual physical extents and supply the original stable records.
/// Only Server grants or spends these pages.
pub(super) unsafe fn input(
    allowance: &'static Allowance,
    direct: Direct,
) -> limen_server::entry::boot::Direct {
    use limen_server::{
        entry::boot::{self, DirectStorage, Region},
        utils::allocator::treaty::LookupObservation,
    };
    use metal::model::ByteLength;
    static mut STORAGE: DirectStorage = DirectStorage::new();
    static mut REGIONS: MaybeUninit<[Region; 1]> = MaybeUninit::uninit();
    static mut SCRATCH: [LookupObservation; 3] = [LookupObservation::EMPTY; 3];
    let range = direct.region.physical;
    assert_eq!(range.length().get(), DIRECT_PAGES * PAGE_BYTES);
    let page = |index| {
        range
            .start()
            .advance(ByteLength::new(index * PAGE_BYTES))
            .unwrap()
            .range(ByteLength::new(PAGE_BYTES))
            .unwrap()
    };
    boot::Direct {
        allowance,
        delayed: unsafe {
            (&mut *(&raw mut REGIONS)).write([Region::new(direct.region, direct.evidence)])
        },
        routes: [page(0), page(1)],
        units: [page(2), page(3)],
        extension: (DIRECT_PAGES > 4).then(|| page(4)),
        storage: unsafe { &mut *(&raw mut STORAGE) },
        mapped,
        observations: unsafe { &mut *(&raw mut SCRATCH) },
    }
}

/// The image supplies a separate execution route for each Work.
pub(super) unsafe fn payload(
    image: metal::processor::treaty::user::Image,
    clock_domain: u64,
) -> limen_server::entry::boot::Payload {
    use limen_server::entry::boot::{Endpoint, Payload, Service, Work, observer};
    use limen_treaty::start;
    static mut WORK: [Work; JOBS] = [const { Work::new(observer::work_entry) }; JOBS];
    static mut SERVICES: [Service; JOBS] = [const { Service::new() }; JOBS];
    static mut ENDPOINTS: [MaybeUninit<Endpoint>; JOBS] = [MaybeUninit::uninit(); JOBS];
    static mut DESCRIPTIONS: [MaybeUninit<start::RouteDescription>; JOBS] =
        [MaybeUninit::uninit(); JOBS];
    static mut WORDS: [u64; JOBS] = [0; JOBS];
    static mut SCRATCH: [u64; 3 * JOBS] = [0; 3 * JOBS];
    static mut IDENTITIES: [[u64; 2]; JOBS] = [[0; 2]; JOBS];
    unsafe {
        Payload {
            image,
            clock_domain,
            manifest: &limen_treaty::manifest::EMPTY,
            work: &mut *(&raw mut WORK),
            services: &mut *(&raw mut SERVICES),
            endpoints: &mut *(&raw mut ENDPOINTS),
            descriptions: &mut *(&raw mut DESCRIPTIONS),
            handles: &mut *(&raw mut WORDS),
            workspace: start::Workspace {
                handles: &mut *(&raw mut SCRATCH),
                identities: &mut *(&raw mut IDENTITIES),
            },
        }
    }
}

use limen_server::units::loader::{Destination, Loaded};
static mut LOADED: Option<Loaded> = None;
static DESTINATION: Destination = Destination::new();

/// Called once by the ordinary kernel Loader on its own stack.
pub(super) fn load(current: &mut limen_server::cross::continuation::Current) -> u64 {
    let (root, image) = super::load();
    let records = limen_server::entry::boot::observer::records();
    let loaded = unsafe { DESTINATION.load(current, root, image, records) };
    unsafe { (&raw mut LOADED).write(Some(loaded)) };
    0
}
pub(super) fn loaded() -> Loaded {
    unsafe { (&mut *(&raw mut LOADED)).take().unwrap() }
}

use limen_server::{
    basis::{cell::CellPermit, nest::SpanId, pend::PendPool},
    cross::custody::internal::Custody,
    units::arguments,
};
pub(crate) struct Arguments {
    kernel: arguments::Candidate,
    pub(crate) first: arguments::Candidate,
    pub(crate) next: arguments::Candidate,
    pub(crate) pool: &'static PendPool<CellPermit>,
}

pub(crate) fn prepare(
    allowance: &'static Allowance,
    pool: &'static PendPool<CellPermit>,
    start: u64,
    access: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> Arguments {
    static mut KERNEL: arguments::Storage = arguments::Storage::new();
    static mut INITIAL: arguments::Storage = arguments::Storage::new();
    static mut NEXT: arguments::Storage = arguments::Storage::new();
    let range = |base| {
        metal::model::PhysicalAddress::new(base)
            .range(metal::model::ByteLength::new(2 * PAGE_BYTES))
            .unwrap()
    };
    unsafe {
        Arguments {
            kernel: (&mut *(&raw mut KERNEL)).prepare(
                allowance,
                metal::model::PhysicalAddress::new(start + 4 * PAGE_BYTES)
                    .range(metal::model::ByteLength::new(FIRST_BYTES as u64))
                    .unwrap(),
                access,
            ),
            first: (&mut *(&raw mut INITIAL)).prepare(allowance, range(start), access),
            next: (&mut *(&raw mut NEXT)).prepare(allowance, range(start + 2 * PAGE_BYTES), access),
            pool,
        }
    }
}

pub(crate) struct Writing {
    first: arguments::Writer,
    next: arguments::Candidate,
    pool: &'static PendPool<CellPermit>,
    span: SpanId,
    address: usize,
}
impl Arguments {
    pub(crate) unsafe fn open(
        self,
        home: &mut Custody<'_, '_>,
        span: SpanId,
        address: usize,
    ) -> Writing {
        use limen_treaty::model::{NestAddress, NestRange};
        static mut ORIGINAL: MaybeUninit<arguments::Writer> = MaybeUninit::uninit();
        let base = address + 4 * PAGE;
        let window = NestRange::new(
            NestAddress::new((base - PAGE) as u64),
            NestAddress::new((base + FIRST_BYTES) as u64),
        )
        .unwrap();
        let (reserved, payload) = home.reserve_stack(window, FIRST_BYTES as u64).unwrap();
        assert_eq!(payload.start().get(), base as u64);
        unsafe {
            let stack = (&mut *(&raw mut ORIGINAL))
                .write(self.kernel.open(home, reserved, base, self.pool));
            stack.bytes().fill(MARK);
            (&mut *(&raw mut BASES))[0] = base;
            stack
                .supply_stack(home, &mut *(&raw mut POSITIONS))
                .unwrap();
        }
        let first = unsafe { self.first.open(home, span, address, self.pool) };
        Writing {
            first,
            next: self.next,
            pool: self.pool,
            span,
            address,
        }
    }
}
pub(crate) struct Loader {
    initial: arguments::Pages,
    next: arguments::Candidate,
    pool: &'static PendPool<CellPermit>,
    span: SpanId,
    address: usize,
}
impl Writing {
    pub(crate) unsafe fn close(self, home: &mut Custody<'_, '_>) -> Loader {
        let initial = unsafe { self.first.close(home) };
        Loader {
            initial,
            next: self.next,
            pool: self.pool,
            span: self.span,
            address: self.address,
        }
    }
}

static mut RETURN: Option<(arguments::Pages, &'static Allowance, u64)> = None;
impl Loader {
    #[inline(never)]
    pub(crate) unsafe fn fill(
        self,
        home: &mut Custody<'_, '_>,
        allowance: &'static Allowance,
    ) -> usize {
        use limen_treaty::start::{Description, Start, Workspace};
        unsafe { self.initial.refund() };
        let before = allowance.balance().unwrap().occupied().get();
        let mut writer = unsafe { self.next.open(home, self.span, self.address, self.pool) };
        {
            let bytes = unsafe { writer.bytes() };
            assert!(bytes.iter().all(|b| *b == 0));
            let workspace = || Workspace {
                handles: &mut [],
                identities: &mut [],
            };
            let description = Description {
                clock_domain: 1,
                handles: &[],
                routes: &[],
                arguments: b"success!",
            };
            let len = description.write(bytes, workspace()).unwrap();
            let start = Start::read(&bytes[..len], workspace()).unwrap();
            assert_eq!(start.arguments(), b"success!");
        }
        let pages = unsafe { writer.close(home) };
        let physical = pages.range().start().get() as usize;
        unsafe { (&raw mut RETURN).write(Some((pages, allowance, before))) };
        metal::boot::treaty::write(
            "PASS successor Start prepared after Seal and both temporary writer leaves removed\n",
        );
        physical
    }
}
pub(super) fn refund() {
    let (pages, allowance, before) = unsafe { (&mut *(&raw mut RETURN)).take().unwrap() };
    assert_eq!(allowance.balance().unwrap().occupied().get(), before);
    unsafe { pages.refund() };
    assert_eq!(
        allowance.balance().unwrap().occupied().get() + 2 * PAGE_BYTES,
        before
    );
    metal::boot::treaty::write(
        "PASS independent Loader Cell refunded, exact physical range reissued and returned\n",
    );
}

#[cfg(not(target_arch = "aarch64"))]
pub(crate) unsafe fn retain(usage: &mut limen_server::entry::boot::Resident, second: bool) {
    use metal::memory::mmu::internal::Prefixes;
    static mut FIRST: Prefixes = Prefixes::new();
    static mut NEXT: Prefixes = Prefixes::new();
    let storage = if second {
        unsafe { &mut *(&raw mut NEXT) }
    } else {
        unsafe { &mut *(&raw mut FIRST) }
    };
    usage.retain_prefixes(storage).unwrap();
}
