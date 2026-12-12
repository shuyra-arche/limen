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
pub(super) unsafe fn material(
    routes: &'static PendPool<Grant>,
    units: &'static PendPool<UnitPermit>,
) -> limen_server::entry::boot::Supply<3, 2, { COUNT + 1 }, COUNT> {
    static mut RECORDS: [UnitRecord<KernelBinding>; 4] = [const { UnitRecord::EMPTY }; 4];
    static mut ADMISSIONS: Admissions<2> = Admissions::new();
    static mut PARTICIPANTS: Participants<{ COUNT + 1 }> = Participants::new();
    static mut LAUNCHES: MaybeUninit<[Launch; COUNT - 1]> = MaybeUninit::uninit();
    let launches = unsafe {
        (&mut *(&raw mut LAUNCHES)).write(core::array::from_fn(|i| {
            Launch::new(processors()[i + 1].id, super::minor(i), true)
        }))
    };
    static mut STACKS: Stacks<3> = Stacks::new();
    static mut K_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut U_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut WORK_STACK: Stack<{ 64 * 1024 }> = Stack::new();

    static mut DISPATCH: Dispatchers<Occupancy, COUNT> = Dispatchers::new();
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
    let dispatchers = unsafe { &mut *(&raw mut DISPATCH) };
    unsafe { supply(dispatchers) };

    limen_server::entry::boot::Supply {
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

pub(crate) const DIRECT_PAGES: u64 = 4;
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
pub(super) unsafe fn fund(
    allowance: &Allowance,
    direct: Direct,
) -> (&'static PendPool<Grant>, &'static PendPool<UnitPermit>) {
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
    let (routes, units) = range.split(middle).unwrap();
    let before = allowance.balance().unwrap().occupied().get();
    let routes = unsafe { (&mut *(&raw mut ROUTES)).fund(allowance, routes, mapped) };
    let units = unsafe { (&mut *(&raw mut UNITS)).fund(allowance, units, mapped) };
    let owners = unsafe { (&mut *(&raw mut OWNERS)).write((routes, units)) };
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        before + range.length().get()
    );
    metal::boot::treaty::write(
        "PASS delayed Direct admitted once and used for Route and Unit pools\n",
    );
    (owners.0.pend, owners.1.pend)
}
