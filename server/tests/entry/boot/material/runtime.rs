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
        pend::PendPool,
        room::{Admissions, Occupancy, Participants},
        unit::{Stacks, UnitPermit, UnitRecord},
    },
    cross::continuation::KernelBinding,
    entry::boot::Launch,
    units::request::Grant,
};
pub(super) const JOBS: usize = if COUNT >= 4 { 2 } else { 1 };
const STACKS: usize = JOBS + 2;
use limen_server::{
    basis::cage::Segment,
    utils::allocator::treaty::pool::{GroupSlot, Pool},
};
pub(super) struct Pools {
    extension: Option<&'static Pool<'static, Segment>>,
    routes: &'static PendPool<Grant>,
    units: &'static PendPool<UnitPermit>,
}
const MARK: u8 = 0xa5;
const BYTES: usize = 64 * 1024;
static mut BASES: [usize; STACKS] = [0; STACKS];
static mut BACKING: [Stack<BYTES>; STACKS] = [const { Stack::new() }; STACKS];

/// The terminal observer has left all Unit stacks. Inspect touched bytes,
/// including native frame padding, without interpreting them as Rust values.
/// This lower bound is evidence for the tested image only.
pub(super) fn finish() -> ! {
    use core::{arch::asm, fmt::Write};
    if let Some(mut console) = metal::boot::treaty::console() {
        for (index, base) in unsafe { BASES }.into_iter().enumerate() {
            let mut untouched = 0;
            while untouched < BYTES {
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
                BYTES - untouched,
                BYTES
            );
        }
    }
    guest::finish()
}

pub(super) unsafe fn material(
    Pools {
        extension,
        routes,
        units,
    }: Pools,
) -> limen_server::entry::boot::Supply<STACKS, 2, { COUNT + 1 }, COUNT> {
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
    static mut POSITIONS: Stacks<STACKS> = Stacks::new();

    static mut DISPATCH: Dispatchers<Occupancy, COUNT> = Dispatchers::new();
    let stacks = unsafe { &mut *(&raw mut POSITIONS) };
    for (index, stack) in unsafe { &mut *(&raw mut BACKING) }.iter_mut().enumerate() {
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
        extension,
        stacks,
        dispatchers,
        routes,
        units,
        launches,
        records: unsafe { &mut *(&raw mut RECORDS) },
        admissions: unsafe { &mut *(&raw mut ADMISSIONS) },
        participants: unsafe { &mut *(&raw mut PARTICIPANTS) },
    }
}

use limen_server::{
    entry::boot::Retirement,
    utils::{
        allocator::treaty::{Allowance, RegionDescription},
        sync::treaty::TurnMode::Fast,
    },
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
    let address = plan().direct_address(physical.start().get()).unwrap();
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

/// Called only on the admitted Major once the final root has been confirmed.
pub(super) unsafe fn fund(allowance: &Allowance, direct: Direct) -> Pools {
    use super::pend;
    static mut ROUTES: pend::Storage<Grant> = pend::Storage::new();
    static mut UNITS: pend::Storage<UnitPermit> = pend::Storage::new();
    static mut OWNERS: MaybeUninit<(pend::Funding<Grant>, pend::Funding<UnitPermit>)> =
        MaybeUninit::uninit();
    let source = allowance.source();
    let range = direct.region.physical;
    assert_eq!(range.length().get(), DIRECT_PAGES * PAGE_BYTES);
    assert!(source.regions().all(|(_, r)| !r.physical.overlaps(range)));
    assert_eq!(
        plan().direct().unwrap().bytes(),
        u128::from(range.length().get())
    );
    let mut grant = unsafe { direct.evidence.grant(source, direct.region) }.unwrap();
    let id = grant.admit(Fast).unwrap();
    assert_eq!(grant.admit(Fast), Ok(id));
    let middle = range
        .start()
        .advance(metal::model::ByteLength::new(2 * PAGE_BYTES))
        .unwrap();
    let before = allowance.balance().unwrap().occupied().get();
    let (range, extension) = if DIRECT_PAGES > 4 {
        use limen_server::{
            basis::pend::initial::InitialSpend, utils::allocator::treaty::AllocationConstruction,
        };
        static mut EXTRA: InitialSpend = InitialSpend::new();
        static RECORD: AllocationConstruction = AllocationConstruction::new();
        static mut GROUPS: [GroupSlot<'static, Segment>; 1] = [GroupSlot::EMPTY];
        static mut POOL: MaybeUninit<Pool<'static, Segment>> = MaybeUninit::uninit();
        static mut OWNER: MaybeUninit<pend::group::Group<Segment>> = MaybeUninit::uninit();
        let (base, extra) = range
            .split(
                middle
                    .advance(metal::model::ByteLength::new(2 * PAGE_BYTES))
                    .unwrap(),
            )
            .unwrap();
        let group = unsafe {
            EXTRA = InitialSpend::new().within(extra);
            pend::group::group(
                allowance,
                extra,
                mapped,
                &*(&raw const EXTRA),
                &RECORD,
                &mut *(&raw mut GROUPS),
                &mut *(&raw mut POOL),
            )
        };
        let owner = unsafe { (&mut *(&raw mut OWNER)).write(group) };
        (base, Some(owner.pool))
    } else {
        (range, None)
    };
    let (routes, units) = range.split(middle).unwrap();
    let routes = unsafe { (&mut *(&raw mut ROUTES)).fund(allowance, routes, mapped) };
    let units = unsafe { (&mut *(&raw mut UNITS)).fund(allowance, units, mapped) };
    let owners = unsafe { (&mut *(&raw mut OWNERS)).write((routes, units)) };
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        before + DIRECT_PAGES * PAGE_BYTES
    );
    metal::boot::treaty::write(
        "PASS delayed Direct admitted once and used for Route and Unit pools\n",
    );
    Pools {
        routes: owners.0.pend,
        units: owners.1.pend,
        extension,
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
