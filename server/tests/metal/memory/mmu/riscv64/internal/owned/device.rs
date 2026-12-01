//! A CPU and an unbound device use successive slots in one Nest directory.
use super::*;
pub(super) use iommu::translation::Sv39;
use limen_server::metal::memory::{
    access::treaty::device::DeviceWindow,
    mmu::{external::iommu, table::TableStore},
};

type DeviceTable = TableStore<CellPage, Sv39>;
static mut TABLE: MaybeUninit<DeviceTable> = MaybeUninit::uninit();
static CONSTRUCTION: AllocationConstruction = AllocationConstruction::new();
static CELL: CellSlot = CellSlot::new();
static ADMIN: DirectSlot<nest::ContextPermit> = DirectSlot::new();
static RECEIVER: DirectSlot<nest::ContextPermit> = DirectSlot::new();

pub(super) fn registers(boot: &Boot<'_>) -> PhysicalRange {
    let tree = boot.device_tree_description().unwrap();
    let mut ranges = tree
        .nodes()
        .filter_map(|node| iommu::registers(node).unwrap());
    let range = ranges.next().unwrap();
    assert!(ranges.next().is_none());
    range
}

// The QEMU virt IOMMU registers have device PMAs. Retain their identity
// mapping only in the major's trusted fixed kernel layout.
pub(super) fn map_registers(tree: &mut Tree<'_>, range: PhysicalRange) {
    use limen_server::metal::memory::mmu::internal::riscv64::map_io_page;
    assert!(range.start().get().is_multiple_of(PAGE));
    assert!(range.end().get().is_multiple_of(PAGE));
    for address in (range.start().get()..range.end().get()).step_by(PAGE as usize) {
        let leaf = tree.node(0, address);
        tree.node(1, address);
        tree.node(2, address);
        let index = FORMAT.index(InternalAddress::new(address), 0).unwrap();
        let physical = PhysicalAddress::new(address);
        assert_eq!(
            unsafe {
                map_io_page(
                    leaf.store,
                    leaf.id,
                    index,
                    range,
                    physical,
                    LeafAccess::ReadExecute,
                    Fast,
                )
            },
            Err(TableError::Layout)
        );
        assert_eq!(
            unsafe {
                map_io_page(
                    leaf.store,
                    leaf.id,
                    index,
                    range,
                    range.end(),
                    LeafAccess::ReadWrite,
                    Fast,
                )
            },
            Err(TableError::Layout)
        );
        unsafe {
            map_io_page(
                leaf.store,
                leaf.id,
                index,
                range,
                physical,
                LeafAccess::ReadWrite,
                Fast,
            )
        }
        .unwrap();
    }
}

fn observe<T>(mut check: impl FnMut() -> Result<T, iommu::Error>) -> T {
    for _ in 0..100_000 {
        match check() {
            Ok(value) => return value,
            Err(iommu::Error::Busy) => core::hint::spin_loop(),
            Err(error) => panic!("device control: {error:?}"),
        }
    }
    panic!("device control did not settle")
}

pub(super) fn with_controller(range: PhysicalRange, check: impl FnOnce(Sv39)) {
    // The major now uses the installed Nest root. No native directory is
    // installed and this independent control page is still accessible.
    assert_ne!(Context::current(), Some(Context::BARE));
    let mut window =
        unsafe { DeviceWindow::admit(range, InternalAddress::new(range.start().get())).unwrap() };
    static mut DIRECTORY: iommu::directory::Page = iommu::directory::Page::EMPTY;
    static mut SEQUENCE: iommu::Sequence = iommu::Sequence::FRESH;
    let storage = iommu::Storage {
        physical: PhysicalAddress::new((&raw mut DIRECTORY).addr() as u64),
        page: unsafe { &mut *(&raw mut DIRECTORY) },
        bindings: &mut [None],
        sequence: unsafe { &mut *(&raw mut SEQUENCE) },
    };
    let mut controller =
        unsafe { iommu::Controller::admit(&mut window, iommu::DeviceOrder::native(), storage) }
            .unwrap();
    let profile = Sv39::from_profile(controller.profile()).unwrap();
    unsafe { controller.begin_shut() }.unwrap();
    assert_eq!(
        observe(|| controller.observe_directory()),
        iommu::Directory::Off
    );
    unsafe { controller.begin_install() }.unwrap();
    assert_eq!(
        observe(|| controller.observe_directory()),
        iommu::Directory::One
    );
    static mut QUEUE: iommu::queue::Page = iommu::queue::Page::EMPTY;
    let address = PhysicalAddress::new((&raw mut QUEUE).addr() as u64);
    unsafe { controller.open_queue(&mut *(&raw mut QUEUE), address) }.unwrap();
    check(profile);
    let (page, returned) = observe(|| controller.shut_queue());
    assert_eq!(returned, address);
    assert_eq!(ptr::from_ref(page).addr() as u64, address.get());
    unsafe { controller.begin_shut() }.unwrap();
    assert_eq!(
        observe(|| controller.observe_directory()),
        iommu::Directory::Off
    );
    assert_eq!(
        controller.retained_root().unwrap().get(),
        (&raw mut DIRECTORY).addr() as u64
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-device-control translated-mmio=1 directory-off=1 queue-returned=1 original-directory-retained=1\n",
    );
}

pub(super) struct Fixture {
    store: &'static DeviceTable,
    allocation: AllocationId,
    root: iommu::table::FrozenTree<CellPage>,
}

impl Fixture {
    pub(super) fn prepare(tree: &Tree<'_>, format: Sv39) -> Self {
        let material = tree.table_page(TABLE_SLOTS, &CONSTRUCTION);
        let allocation = material.id();
        let store = unsafe { (&mut *(&raw mut TABLE)).write(DeviceTable::new(format, 2)) };
        let id = publish_table_cell(store, &CELL, tree.handle, material, Fast)
            .ok()
            .unwrap();
        store.prepare(id, Fast).unwrap();
        store.accept(id, Fast).unwrap();
        store.initialize(id, Fast).unwrap();
        let root = iommu::table::FrozenTree::prepare(store, id, Fast).unwrap();
        Self {
            store,
            allocation,
            root,
        }
    }

    pub(super) fn reject_full(mut self, owner: &mut LocalNest<'_, '_>) -> Self {
        let id = self.root.id();
        let (root, error) = unsafe { owner.create_device_context(self.root, &ADMIN, Fast) }
            .err()
            .unwrap();
        assert_eq!(error, nest::Error::Capacity);
        assert_eq!(root.id(), id);
        self.root = root;
        self
    }

    pub(super) fn check(
        self,
        nest: &Nest,
        owner: &mut LocalNest<'_, '_>,
        tree: &Tree<'_>,
    ) -> nest::ContextId {
        let charged = tree.allowance.balance().unwrap().occupied().get();
        let original = self.root.id();
        // The sole original was frozen empty and has never been installed.
        let (id, admin, _) = unsafe { owner.create_device_context(self.root, &ADMIN, Fast) }
            .ok()
            .unwrap();
        assert_eq!(id.nest(), owner.id());
        assert_eq!(nest.inspect_context(admin, Fast).unwrap().root, original);
        assert_eq!(
            owner.offer_cpu_context(id, smp::peer()),
            Err(nest::Error::Scope)
        );
        assert_eq!(nest.context_cpu_use(id), Ok(None));
        assert!(matches!(
            owner.derive_context(admin, &RECEIVER, nest::ContextRights::BindUnit, Fast),
            Err(nest::Error::Scope)
        ));
        let (inspect, _) = owner
            .derive_context(admin, &RECEIVER, nest::ContextRights::Inspect, Fast)
            .unwrap();
        assert_eq!(
            nest.shut_context_authorized(inspect, Fast),
            Err(nest::Error::Scope)
        );
        nest.shut_context_authorized(admin, Fast).unwrap();
        assert_eq!(
            owner.advance_context_retirement(id, Fast),
            Ok(Progress::Pending)
        );
        assert_eq!(
            nest.inspect_context(inspect, Fast).unwrap().phase,
            nest::Phase::Draining
        );
        for _ in 0..16 {
            if owner.advance_context_retirement(id, Fast).unwrap() == Progress::Retired {
                break;
            }
        }
        assert_eq!(self.store.locate(self.allocation), Ok(None));
        assert_eq!(
            tree.allowance.balance().unwrap().occupied().get() + PAGE,
            charged
        );
        assert_eq!(nest.inspect_context(inspect, Fast), Err(nest::Error::Gone));
        inspect.release().unwrap();
        admin.release().unwrap();
        limen_server::metal::platform::boot::treaty::write(
            "PASS nest-device-context shared-directory=1 capacity-return=1 cpu-refused=1 unit-refused=1 exact-refund=1\n",
        );
        id
    }
}
