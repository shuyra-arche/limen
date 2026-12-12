//! Slot pages for the two processors of the sealed images. Their backing is
//! packed in the image without guard or stride padding. Both CPUs use
//! their final virtual stack before the first ordinary dispatcher entry.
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

static mut PROCESSORS: MaybeUninit<[Processor<'static>; 2]> = MaybeUninit::uninit();
static mut PLAN: MaybeUninit<Plan<'static>> = MaybeUninit::uninit();

/// Called once during initial construction, before any root loan.
pub(crate) unsafe fn geometry(
    major: usize,
    peer: usize,
    base: u64,
    private: Pages,
    retained: &[Pages],
    inherited: Pages,
    direct: Pages,
    protected: Pages,
) -> limen_server::entry::boot::Geometry {
    let processors = unsafe {
        (&mut *(&raw mut PROCESSORS)).write([
            super::PRIMARY.processor(major),
            super::SECONDARY.processor(peer),
        ])
    };
    static mut RESERVED: MaybeUninit<[Pages; 1]> = MaybeUninit::uninit();
    static mut RAM: MaybeUninit<[Pages; 1]> = MaybeUninit::uninit();
    let reserved = unsafe { (&mut *(&raw mut RESERVED)).write([inherited]) };
    let ram = unsafe { (&mut *(&raw mut RAM)).write([direct]) };
    let input = Input {
        private,
        shared: Pages::new(base, (base + 3 * WIDTH).into()).unwrap(),
        reserved,
        fixed: &[],
        ram,
        devices: &[],
        dynamic: 0,
        boundary: PAGE_BYTES,
        major: ProcessorId::new(major),
        processors,
    };
    limen_server::entry::boot::Geometry {
        input,
        retained: retained.try_into().unwrap(),
        protected,
        position: unsafe { &mut *(&raw mut PLAN) },
    }
}

pub(crate) fn check(peer: usize, protected: Pages) {
    let plan = plan();
    assert!(plan.direct_address(protected.start()).is_none());
    assert!(plan.direct_address((protected.end() - 1) as u64).is_none());
    let mut index = 0;
    plan.positions(ProcessorId::new(peer), |p| {
        if index == 1 {
            assert_eq!(p.start as usize, PEER_MINOR);
        }
        index += 1;
    })
    .unwrap();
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

pub(super) unsafe fn supply<T>(set: &mut Dispatchers<T, 2>) {
    // The dedicated RAM page has no allocator or device owner. Exercise
    // the real Direct mapping only after installing the permanent root.
    let direct = plan().direct().unwrap();
    let probe = ptr::with_exposed_provenance_mut::<u64>(direct.start() as usize);
    unsafe {
        probe.write_volatile(0x0121_2657);
        assert_eq!(probe.read_volatile(), 0x0121_2657);
        probe.write_volatile(0);
    }
    let [_, minor, _, panic] = addresses();
    set.supply::<{ stack::MINOR }>(0, unsafe { &mut *ptr::with_exposed_provenance_mut(minor) })
        .ok()
        .unwrap();
    set.supply_panic(0, unsafe { &mut *ptr::with_exposed_provenance_mut(panic) })
        .ok()
        .unwrap();
    set.supply_panic(1, unsafe {
        &mut *ptr::with_exposed_provenance_mut(panic + WIDTH as usize)
    })
    .ok()
    .unwrap();
}

use limen_server::{
    basis::{
        pend::PendPool,
        room::Occupancy,
        unit::{Stacks, UnitPermit},
    },
    units::request::Grant,
};
pub(super) unsafe fn material(
    routes: &'static PendPool<Grant>,
    units: &'static PendPool<UnitPermit>,
) -> limen_server::entry::boot::Supply {
    static mut STACKS: Stacks<3> = Stacks::new();
    static mut K_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut U_STACK: Stack<{ 64 * 1024 }> = Stack::new();
    static mut WORK_STACK: Stack<{ 64 * 1024 }> = Stack::new();

    static mut DISPATCH: Dispatchers<Occupancy, 2> = Dispatchers::new();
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
        minor: &super::MINOR,
    }
}
