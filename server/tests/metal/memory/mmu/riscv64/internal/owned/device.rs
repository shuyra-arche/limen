//! A CPU and an unbound device use successive slots in one Nest directory.
use super::*;
use guest::command::{CommandControl, Direction};
use limen_server::basis::mapping::Qualification;
use limen_server::basis::mapping::{DeckClose, DeckPublication};
use limen_server::custody::external;
use limen_server::custody::internal::Custody;
use metal::memory::mmu::external::usage::controller::source::Route;
use metal::{
    description::treaty::devicetree::{DeviceTree, NodeId},
    pci::EcamBusMaster,
};
#[path = "../../../../../../../../verify/image/guest/pci/aperture.rs"]
mod aperture;
#[path = "../../../../../../../../verify/image/guest/pci/edu_request.rs"]
mod edu_request;
#[path = "device_topology.rs"]
mod topology;
pub(super) use topology::check_group_expansion;
#[path = "../../external/iommu/fixed_topology.rs"]
mod census;
const RID: u16 = 6 << 3;
const PEER_RID: u16 = 7 << 3;
#[derive(Clone, Copy)]
pub(super) struct Controls<'a> {
    pub(super) controller: PhysicalRange,
    pub(super) config: PhysicalRange,
    pub(super) bar: PhysicalRange,
    pub(super) peer_config: PhysicalRange,
    pub(super) peer_bar: PhysicalRange,
    host: NodeId<'a>,
}
pub(super) use iommu::translation::Sv39;
use {
    metal::memory::{access::treaty::register::RegisterWindow, mmu::table::TableStore},
    metal_riscv64::mmu::iommu,
};

type DeviceTable = TableStore<CellPage, Sv39>;
static QUALIFICATION: Qualification = Qualification::new();
static PRIOR_QUALIFICATION: Qualification = Qualification::new();

static mut TABLE: MaybeUninit<DeviceTable> = MaybeUninit::uninit();
static CONSTRUCTION: AllocationConstruction = AllocationConstruction::new();
static CELL: CellStorage = CellStorage::for_table();
static ADMIN: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
static RECEIVER: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();

pub(super) fn registers<'a>(tree: &DeviceTree<'a>) -> Controls<'a> {
    let mut hosts = tree.nodes().filter(|node| {
        node.compatible(b"pci-host-ecam-generic").unwrap() && node.enabled().unwrap()
    });
    let host = hosts.next().unwrap();
    assert!(hosts.next().is_none());
    let route = host.pci_singleton_iommu_route(RID).unwrap().unwrap();
    let controller = iommu::registers(tree.node(route.controller).unwrap())
        .unwrap()
        .unwrap();
    census::check(host);
    let peer_config = host.pci_ecam_function(PEER_RID).unwrap();
    let mut peer_ecam = unsafe {
        RegisterWindow::admit(peer_config, InternalAddress::new(peer_config.start().get()))
    }
    .unwrap();
    let peer_bar = aperture::prepare(&mut peer_ecam, host, PEER_RID, Some(1), order);
    let config = host.pci_ecam_function(RID).unwrap();
    let mut ecam = unsafe {
        RegisterWindow::admit(config, InternalAddress::new(config.start().get())).unwrap()
    };
    let bar = aperture::prepare(&mut ecam, host, RID, Some(0), order);
    Controls {
        controller,
        config,
        bar: PhysicalAddress::new(bar)
            .range(ByteLength::new(PAGE))
            .unwrap(),
        peer_config,
        peer_bar: PhysicalAddress::new(peer_bar)
            .range(ByteLength::new(PAGE))
            .unwrap(),
        host: host.id(),
    }
}

fn order() {
    unsafe { asm!("fence iorw, iorw", options(nostack)) };
}

use core::sync::atomic::{AtomicBool, Ordering};
pub(super) static HOLD_DRAIN: AtomicBool = AtomicBool::new(false);
pub(super) static LOSE_SUBMIT_ACK: AtomicBool = AtomicBool::new(false);
pub(super) static PEER_HOLD_DRAIN: AtomicBool = AtomicBool::new(false);
pub(super) static NATIVE_RUNNING: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
use limen_server::utils::sync::treaty::TurnLock;
pub(super) static REVOKE_IN_PREFLIGHT: TurnLock<Option<pend::BranchRevoker>> = TurnLock::new(None);
pub(super) static REVOKE_AT_ISSUE: TurnLock<Option<pend::BranchRevoker>> = TurnLock::new(None);

// The local CPU retains the original translations even when the issuing
// callback has returned and the requester can only poll its drains.
type Loan = core::cell::RefCell<Option<metal::memory::mmu::internal::Translation<CellPage>>>;
pub(super) struct Bars([Loan; 2]);

impl Bars {
    pub(super) fn pending(&self) -> [bool; 2] {
        self.0
            .each_ref()
            .map(|position| position.borrow().is_some())
    }

    // The User has stopped. Always try both positions, including after a
    // partial install. An interrupted removal keeps its original translation.
    pub(super) fn withdraw(&self, owner: &mut Custody<'_, '_>) -> Result<(), mapping::Error> {
        let mut result = Ok(());
        for position in &self.0 {
            let mut loan = position.borrow_mut();
            if loan.is_some() {
                result = result.and(unsafe { owner.withdraw_registers(&mut loan, Fast) });
                if loan.is_none() {
                    assert_eq!(
                        unsafe { owner.withdraw_registers(&mut loan, Fast) },
                        Err(mapping::Error::Gone)
                    );
                }
            }
        }
        result
    }
}

pub(super) struct Traffic {
    registers: RegisterWindow<'static>,
    loan: &'static Loan,
    peer: bool,
}

impl Traffic {
    pub(super) unsafe fn lend(
        &mut self,
        owner: &mut Custody<'_, '_>,
        address: u64,
    ) -> Result<(), mapping::Error> {
        let address = InternalAddress::new(address);
        let mut loan = self.loan.borrow_mut();
        unsafe {
            owner.lend_registers(&mut self.registers, address, &mut loan, Fast)?;
            assert_eq!(
                owner.lend_registers(&mut self.registers, address, &mut loan, Fast),
                Err(mapping::Error::Busy)
            );
        }
        drop(loan);
        assert!(!metal::memory::access::treaty::Drain::drained(self));
        Ok(())
    }
}

// The QEMU EDU completes its one synchronous guest-memory transaction
// before clearing START. Its coherent virt RAM has no posted PCI fabric,
// autonomous traffic or endpoint translations requiring a separate drain.
unsafe impl CommandControl for Traffic {
    fn supports(&self, start: u64, bytes: u64, _: Direction) -> bool {
        if let Some(branch) = REVOKE_IN_PREFLIGHT.acquire(Option::take).unwrap() {
            branch.revoke().unwrap();
        }
        bytes == u64::from(edu_request::BYTES)
            && start <= u64::from(u32::MAX - (edu_request::BYTES - 1))
    }
    unsafe fn submit(&mut self, start: u64, _: u64, dir: Direction) -> bool {
        if let Some(branch) = REVOKE_AT_ISSUE.acquire(Option::take).unwrap() {
            branch.revoke().unwrap();
        }
        let dir = match dir {
            Direction::ReadMemory => edu_request::Direction::FromRam,
            Direction::WriteMemory => edu_request::Direction::ToRam,
        };
        unsafe { edu_request::start(&mut self.registers, order, start as u32, dir) };
        !LOSE_SUBMIT_ACK.swap(false, Ordering::AcqRel)
    }
}
unsafe impl metal::memory::access::treaty::Drain for Traffic {
    fn drained(&mut self) -> bool {
        if !self.loan.try_borrow().is_ok_and(|loan| loan.is_none()) {
            return false;
        }
        let hold = if self.peer {
            &PEER_HOLD_DRAIN
        } else {
            &HOLD_DRAIN
        };
        let drained = edu_request::drained(&mut self.registers, order);
        NATIVE_RUNNING[usize::from(self.peer)].store(!drained, Ordering::Release);
        drained && !hold.load(Ordering::Acquire)
    }
}

// The QEMU virt IOMMU registers have device PMAs. Retain their identity
// mapping only in the major's trusted fixed kernel layout.
pub(super) fn map_registers(tree: &mut Tree<'_>, range: PhysicalRange) {
    use metal::memory::mmu::internal::riscv64::map_io_page;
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

pub(super) fn with_controller(
    tree: &DeviceTree<'_>,
    controls: Controls<'_>,
    check: impl FnOnce(Sv39, &'static external::RequesterSlot, mapping::PierId, &Bars),
) {
    let range = controls.controller;
    // The major now uses the installed Nest root. No native directory is
    // installed and this independent control page is still accessible.
    assert_ne!(Context::current(), Some(Context::BARE));
    static mut WINDOW: MaybeUninit<RegisterWindow<'static>> = MaybeUninit::uninit();
    let window = unsafe {
        (&mut *(&raw mut WINDOW))
            .write(RegisterWindow::admit(range, InternalAddress::new(range.start().get())).unwrap())
    };
    static mut DIRECTORY: iommu::directory::Page = iommu::directory::Page::EMPTY;
    static mut SEQUENCE: iommu::Sequence = iommu::Sequence::FRESH;
    static mut BINDINGS: [Option<iommu::Binding>; 2] = [None; 2];
    let storage = iommu::Storage {
        physical: PhysicalAddress::new((&raw mut DIRECTORY).addr() as u64),
        page: unsafe { &mut *(&raw mut DIRECTORY) },
        bindings: unsafe { &mut *(&raw mut BINDINGS) },
        sequence: unsafe { &mut *(&raw mut SEQUENCE) },
    };
    let mut controller =
        unsafe { iommu::Controller::admit(window, iommu::DeviceOrder::native(), storage) }.unwrap();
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
    let config = unsafe {
        RegisterWindow::admit(
            controls.config,
            InternalAddress::new(controls.config.start().get()),
        )
    }
    .unwrap();
    let source =
        unsafe { EcamBusMaster::admit(config, || asm!("fence iorw, iorw", options(nostack))) }
            .ok()
            .unwrap();
    static mut CONTROLLER: MaybeUninit<iommu::Controller<'static>> = MaybeUninit::uninit();
    let original = unsafe { (&mut *(&raw mut CONTROLLER)).write(controller) };
    let mut original = external::RequesterControl {
        controller: external::Provided::new(original),
        function: source,
    };
    assert!(!original.function.enabled().unwrap());
    let (mut original, rejection) = unsafe {
        external::RequesterSlot::admit(
            &QUALIFICATION,
            Route::DeviceTree(tree, controls.host, RID + 8),
            original,
        )
    }
    .err()
    .unwrap();
    assert_eq!(rejection, mapping::Error::Scope);
    // This EDU has no queued work and the installed directory is empty.
    unsafe { original.function.enable() }.unwrap();
    let (mut original, rejection) = unsafe {
        external::RequesterSlot::admit(
            &QUALIFICATION,
            Route::DeviceTree(tree, controls.host, RID),
            original,
        )
    }
    .err()
    .unwrap();
    assert_eq!(rejection, mapping::Error::Busy);
    original.function.stop().unwrap();
    static mut PRIOR: MaybeUninit<external::RequesterSlot> = MaybeUninit::uninit();
    let prior = unsafe {
        (&mut *(&raw mut PRIOR)).write(
            external::RequesterSlot::admit(
                &PRIOR_QUALIFICATION,
                Route::DeviceTree(tree, controls.host, RID),
                original,
            )
            .ok()
            .unwrap(),
        )
    };
    assert_eq!(
        prior.recheck_pair(tree, controls.host, [RID, PEER_RID]),
        Err(mapping::Error::Scope)
    );
    assert_eq!(
        prior.recheck_topology(Route::DeviceTree(tree, controls.host, RID)),
        Err(mapping::Error::Shut)
    );
    PRIOR_QUALIFICATION.close().unwrap();
    let original = prior
        .reclaim::<external::Provided<iommu::Controller>>()
        .unwrap();
    let (original, error) = unsafe {
        external::RequesterSlot::admit(
            &PRIOR_QUALIFICATION,
            Route::DeviceTree(tree, controls.host, RID),
            original,
        )
    }
    .err()
    .unwrap();
    assert_eq!(error, mapping::Error::Shut);
    let primary = unsafe {
        external::RequesterSlot::admit(
            &QUALIFICATION,
            Route::DeviceTree(tree, controls.host, RID),
            original,
        )
    }
    .ok()
    .unwrap();
    let peer_config = unsafe {
        RegisterWindow::admit(
            controls.peer_config,
            InternalAddress::new(controls.peer_config.start().get()),
        )
    }
    .unwrap();
    let peer_function = unsafe { EcamBusMaster::admit(peer_config, order) }
        .ok()
        .unwrap();
    let registers = unsafe {
        RegisterWindow::admit(
            controls.peer_bar,
            InternalAddress::new(controls.peer_bar.start().get()),
        )
    }
    .unwrap();
    // Constructed once on the major. No other hart receives these positions.
    static mut BARS: Bars = Bars([const { Loan::new(None) }; 2]);
    let bars = unsafe { &*(&raw const BARS) };
    static mut PEER: MaybeUninit<Traffic> = MaybeUninit::uninit();
    let driver = unsafe {
        (&mut *(&raw mut PEER)).write(Traffic {
            loan: &bars.0[1],
            registers,
            peer: true,
        })
    };
    let peer = external::RequesterPeer {
        function: peer_function,
        drain: driver,
    };
    let (primary, peer, error) =
        unsafe { primary.with_peer(tree, controls.host, [RID, RID], peer) }
            .err()
            .unwrap();
    assert_eq!(error, mapping::Error::Scope);
    let group = unsafe { primary.with_peer(tree, controls.host, [RID, PEER_RID], peer) }
        .ok()
        .unwrap();
    static mut SLOT: MaybeUninit<external::RequesterSlot> = MaybeUninit::uninit();
    let slot = unsafe { (&mut *(&raw mut SLOT)).write(group) };
    static mut TRAFFIC: MaybeUninit<Traffic> = MaybeUninit::uninit();
    let mut bar = unsafe {
        RegisterWindow::admit(
            controls.bar,
            InternalAddress::new(controls.bar.start().get()),
        )
        .unwrap()
    };
    assert_eq!(unsafe { bar.read_u32(0) }.unwrap() & 0xffff, 0xed);
    let driver = unsafe {
        (&mut *(&raw mut TRAFFIC)).write(Traffic {
            loan: &bars.0[0],
            registers: bar,
            peer: false,
        })
    };
    unsafe { slot.attach_drain(driver) }
        .map_err(|(_, e)| e)
        .unwrap();
    check(profile, slot, prior.id(), bars);
    slot.detach_drain().unwrap();
    assert!(matches!(
        slot.reclaim::<external::Provided<iommu::Controller>>(),
        Err(mapping::Error::Busy)
    ));
    let (
        external::RequesterControl {
            controller,
            mut function,
        },
        mut peer,
    ) = slot
        .reclaim_pair::<external::Provided<metal_riscv64::mmu::iommu::Controller>>()
        .unwrap();
    let controller = controller.into_original();
    assert_eq!(
        ptr::from_mut(controller).addr(),
        (&raw mut CONTROLLER).addr()
    );
    assert_eq!(function.physical(), controls.config);
    assert_eq!(peer.function.physical(), controls.peer_config);
    assert!(!peer.function.enabled().unwrap());
    assert!(!function.enabled().unwrap());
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
    metal::boot::treaty::write(
        "PASS nest-device-control translated-mmio=1 directory-off=1 queue-returned=1 original-directory-retained=1\n",
    );
}

pub(super) struct Fixture {
    store: &'static DeviceTable,
    allocation: AllocationId,
    root: iommu::table::Root<CellPage, iommu::translation::Sv39>,
}

impl Fixture {
    pub(super) fn prepare(tree: &Tree<'_>, format: Sv39) -> Self {
        Self::allocate(
            tree,
            format,
            unsafe { &mut *(&raw mut TABLE) },
            &CONSTRUCTION,
            &CELL,
        )
    }
    fn allocate(
        tree: &Tree<'_>,
        format: Sv39,
        storage: &'static mut MaybeUninit<DeviceTable>,
        construction: &'static AllocationConstruction,
        cell: &'static CellStorage,
    ) -> Self {
        let material = tree.table_page(TABLE_SLOTS, construction);
        let allocation = material.id();
        let store = storage.write(DeviceTable::new(format, 2));
        let id = publish_table_cell(store, cell, tree.handle, material, Fast)
            .ok()
            .unwrap();
        store.prepare(id, Fast).unwrap();
        store.accept(id, Fast).unwrap();
        store.initialize(id, Fast).unwrap();
        let root = iommu::table::Root::prepare(store, id, Fast).unwrap();
        Self {
            store,
            allocation,
            root,
        }
    }

    pub(super) fn reject_full(
        mut self,
        owner: &mut Custody<'_, '_>,
        deck_supply: &'static PendPool<mapping::DeckPermit>,
    ) -> Self {
        let id = self.root.id();
        let ((root, _slot), error) = unsafe {
            external::attach_owned_provided(
                owner,
                self.root,
                {
                    static mut ROOT_SLOT: external::RootSlot<
                        limen_server::basis::material::table::CellPage,
                        metal_riscv64::mmu::iommu::Controller<'static>,
                    > = external::RootSlot::new();
                    &mut *(&raw mut ROOT_SLOT)
                },
                {
                    static CLOSE: DeckClose = DeckClose::new();
                    DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
                },
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Inspect,
                    mapping::DeckOperation::Shut,
                ])
                .unwrap(),
                Fast,
            )
        }
        .err()
        .unwrap();
        assert_eq!(error, mapping::Error::Capacity);
        assert_eq!(root.id(), id);
        self.root = root;
        self
    }

    pub(super) fn check(
        self,
        nest: &NestStorage,
        owner: &mut Custody<'_, '_>,
        tree: &Tree<'_>,
        deck_supply: &'static PendPool<mapping::DeckPermit>,
    ) -> mapping::DeckId {
        let charged = tree.allowance.balance().unwrap().occupied().get();
        let original = self.root.id();
        // The sole original was frozen empty and has never been installed.
        let (mut native, admin, _) = unsafe {
            external::attach_owned_provided(
                owner,
                self.root,
                {
                    static mut ROOT_SLOT: external::RootSlot<
                        limen_server::basis::material::table::CellPage,
                        metal_riscv64::mmu::iommu::Controller<'static>,
                    > = external::RootSlot::new();
                    &mut *(&raw mut ROOT_SLOT)
                },
                {
                    static CLOSE: DeckClose = DeckClose::new();
                    DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
                },
                mapping::DeckRights::new(&[
                    mapping::DeckOperation::Inspect,
                    mapping::DeckOperation::Shut,
                ])
                .unwrap(),
                Fast,
            )
        }
        .ok()
        .unwrap();
        let id = native.deck();
        assert_eq!(id.nest(), owner.id());
        assert_eq!(native.observe_deck(id).unwrap().root, Some(original));
        assert!(nest.observe_deck(id).unwrap().custody.is_some());
        assert!(matches!(
            owner.nest().locate(owner.id()).derive_deck(
                admin,
                deck_supply,
                &RECEIVER,
                mapping::DeckRights::only(mapping::DeckOperation::AdmitUnit),
                Fast
            ),
            Err(mapping::Error::Scope)
        ));
        let (inspect, _) = owner
            .nest()
            .locate(owner.id())
            .derive_deck(
                admin,
                deck_supply,
                &RECEIVER,
                mapping::DeckRights::only(mapping::DeckOperation::Inspect),
                Fast,
            )
            .unwrap();
        assert_eq!(
            nest.close_deck_authorized(inspect, Fast),
            Err(mapping::Error::Scope)
        );
        nest.close_deck_authorized(admin, Fast).unwrap();
        assert_eq!(
            native.advance_deck_retirement(id, Fast),
            Ok(Progress::Pending)
        );
        assert_eq!(
            nest.inspect_deck(inspect, Fast).unwrap().phase,
            mapping::Phase::Draining
        );
        for _ in 0..16 {
            if native.advance_deck_retirement(id, Fast).unwrap() == Progress::Retired {
                break;
            }
        }
        assert_eq!(self.store.locate(self.allocation), Ok(None));
        assert_eq!(
            tree.allowance.balance().unwrap().occupied().get() + PAGE,
            charged
        );
        assert_eq!(nest.inspect_deck(inspect, Fast), Err(mapping::Error::Gone));
        inspect.release().unwrap();
        admin.release().unwrap();
        deck_authority::settle(nest, owner.id(), deck_supply);
        metal::boot::treaty::write(
            "PASS nest-device-context shared-directory=1 capacity-return=1 unit-refused=1 exact-refund=1\n",
        );
        id
    }
}

pub(super) fn check_binding(
    nest: &NestStorage,
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    format: Sv39,
    source: &'static external::RequesterSlot,
    deck_supply: &'static PendPool<mapping::DeckPermit>,
) {
    static mut TABLE: MaybeUninit<DeviceTable> = MaybeUninit::uninit();
    static CONSTRUCTION: AllocationConstruction = AllocationConstruction::new();
    static CELL: CellStorage = CellStorage::for_table();
    static ADMIN: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static BIND: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static INSPECT: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    let before = tree.allowance.balance().unwrap();
    let page = Fixture::allocate(
        tree,
        format,
        unsafe { &mut *(&raw mut TABLE) },
        &CONSTRUCTION,
        &CELL,
    );
    let original = page.root.id();
    let (mut native, admin, _) = unsafe {
        external::attach_owned_provided(
            owner,
            page.root,
            {
                static mut ROOT_SLOT: external::RootSlot<
                    limen_server::basis::material::table::CellPage,
                    metal_riscv64::mmu::iommu::Controller<'static>,
                > = external::RootSlot::new();
                &mut *(&raw mut ROOT_SLOT)
            },
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(deck_supply, &ADMIN), &CLOSE)
            },
            mapping::DeckRights::new(&[
                mapping::DeckOperation::Inspect,
                mapping::DeckOperation::Shut,
                mapping::DeckOperation::Associate,
            ])
            .unwrap(),
            Fast,
        )
    }
    .ok()
    .unwrap();
    let id = native.deck();
    let (bind, revoker) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &BIND,
            mapping::DeckRights::only(mapping::DeckOperation::Associate),
            Fast,
        )
        .unwrap();
    let (inspect, _) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &INSPECT,
            mapping::DeckRights::only(mapping::DeckOperation::Inspect),
            Fast,
        )
        .unwrap();
    assert_eq!(
        native.bind_requester(id, inspect, source, 5, Fast),
        Err(mapping::Error::Scope)
    );
    assert_eq!(
        native.bind_requester(id, bind, source, 1 << 20, Fast),
        Err(mapping::Error::External(
            metal::memory::mmu::external::usage::controller::Error::Provider(
                iommu::Error::Address as u32
            )
        ))
    );
    assert_eq!(source.association(), Ok(None));
    assert_eq!(
        source
            .association()
            .map(|a| a.filter(|a| a.deck() == id).map(|a| a.id().source())),
        Ok(None)
    );
    let first = native.bind_requester(id, bind, source, 5, Fast).unwrap();
    assert_eq!(native.observe_deck(id).unwrap().root, Some(original));
    let first_binding = first
        .binding
        .detail()
        .expect("original RV64 requester binding");
    assert_eq!(first_binding.input, u32::from(RID));
    assert_eq!(source.association(), Ok(Some(first)));
    assert_eq!(
        native.bind_requester(id, bind, source, 5, Fast),
        Err(mapping::Error::Busy)
    );
    assert_eq!(
        source
            .association()
            .map(|a| a.filter(|a| a.deck() == id).map(|a| a.id().source())),
        Ok(Some(source.id()))
    );
    assert!(matches!(
        source.reclaim::<external::Provided<iommu::Controller>>(),
        Err(mapping::Error::Busy)
    ));
    for _ in 0..100_000 {
        if native.advance_requester(first, source, Fast).unwrap()
            == external::RequesterProgress::Installed
        {
            break;
        }
    }
    assert_eq!(
        native.advance_requester(first, source, Fast),
        Ok(external::RequesterProgress::Installed)
    );
    source.begin_unbind(first).unwrap();
    for _ in 0..100_000 {
        if native.advance_requester(first, source, Fast).unwrap()
            == external::RequesterProgress::Returned
        {
            break;
        }
    }
    assert_eq!(source.association(), Ok(None));
    assert_eq!(native.observe_deck(id).unwrap().root, Some(original));
    // An accepted continuous use outlives its caller. Its exact original
    // branch remains registered while the hardware withdrawal is pending.
    static CHILD: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    static LATE: HoldingSlot<mapping::DeckPermit> = HoldingSlot::new();
    let (child, child_revoker) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            bind,
            deck_supply,
            &CHILD,
            mapping::DeckRights::only(mapping::DeckOperation::Associate),
            Fast,
        )
        .unwrap();
    let active = native
        .bind_requester_continuous(id, child, source, 5, Fast)
        .unwrap();
    for _ in 0..100_000 {
        if native.advance_requester(active, source, Fast).unwrap()
            == external::RequesterProgress::Installed
        {
            break;
        }
    }
    assert_eq!(
        native.advance_requester(active, source, Fast),
        Ok(external::RequesterProgress::Installed)
    );
    let sweep = revoker.revoke().unwrap();
    child.release().unwrap();
    for _ in 0..32 {
        let progress = owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&sweep, Fast)
            .unwrap();
        assert_ne!(progress, mapping::RevocationProgress::Settled);
        if progress == mapping::RevocationProgress::Discovered {
            break;
        }
    }
    // Observing the same child directly finds the handed-off edge already
    // acknowledged but still registered until the original native return.
    let child_sweep = child_revoker.revoke().unwrap();
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&child_sweep, Fast),
        Ok(mapping::RevocationProgress::Discovered)
    );
    assert_eq!(
        nest.inspect_deck(inspect, Fast).unwrap().phase,
        mapping::Phase::Living
    );
    assert_eq!(
        source
            .association()
            .map(|a| a.filter(|a| a.deck() == id).map(|a| a.id().source())),
        Ok(Some(source.id()))
    );
    for _ in 0..100_000 {
        match native.advance_requester(active, source, Fast).unwrap() {
            external::RequesterProgress::Returned => break,
            external::RequesterProgress::Pending => {}
            external::RequesterProgress::Installed => {
                panic!("revoked requester reported installed")
            }
        }
    }
    assert_eq!(source.association(), Ok(None));
    for _ in 0..32 {
        if owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&sweep, Fast)
            .unwrap()
            == mapping::RevocationProgress::Settled
        {
            break;
        }
    }
    assert_eq!(
        owner.nest().locate(owner.id()).advance_revoke(&sweep, Fast),
        Ok(mapping::RevocationProgress::Settled)
    );

    assert_eq!(
        native.bind_requester(id, bind, source, 5, Fast),
        Err(mapping::Error::Pend(pend::Error::Revoked))
    );
    let (late, close) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            admin,
            deck_supply,
            &LATE,
            mapping::DeckRights::only(mapping::DeckOperation::Associate),
            Fast,
        )
        .unwrap();
    let installing = native
        .bind_requester_continuous(id, late, source, 5, Fast)
        .unwrap();
    let late_sweep = close.revoke().unwrap();
    late.release().unwrap();
    // No sweep is delivered. The native owner checks the entire chain
    // before a late hardware acknowledgement can become a positive result.
    for _ in 0..100_000 {
        match native.advance_requester(installing, source, Fast).unwrap() {
            external::RequesterProgress::Returned => break,
            external::RequesterProgress::Pending => {}
            external::RequesterProgress::Installed => panic!("late revoked installation"),
        }
    }
    assert_eq!(
        source
            .association()
            .map(|a| a.filter(|a| a.deck() == id).map(|a| a.id().source())),
        Ok(None)
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&late_sweep, Fast),
        Ok(mapping::RevocationProgress::Settled)
    );
    assert_eq!(
        native.advance_requester(installing, source, Fast),
        Err(mapping::Error::Gone)
    );
    metal::boot::treaty::write(
        "PASS nest-requester-revoke ancestor=1 branch-handoff=1 active-withdrawn=1 late-withdrawn=1 caller-released=1 context-open=1\n",
    );
    let second = native.bind_requester(id, admin, source, 5, Fast).unwrap();
    assert_ne!(first.id(), second.id());
    assert_eq!(source.begin_unbind(first), Err(mapping::Error::Gone));
    assert_eq!(
        native.advance_requester(first, source, Fast),
        Err(mapping::Error::Gone)
    );
    bind.release().unwrap();
    nest.close_deck_authorized(admin, Fast).unwrap();
    admin.release().unwrap();
    assert_eq!(
        native.advance_deck_retirement(id, Fast),
        Ok(Progress::Pending)
    );
    assert_eq!(page.store.locate(page.allocation), Ok(Some(original)));
    for _ in 0..100_000 {
        match native.advance_requester(second, source, Fast).unwrap() {
            external::RequesterProgress::Returned => break,
            external::RequesterProgress::Pending => continue,
            external::RequesterProgress::Installed => panic!("closed context reported installed"),
        }
    }
    assert_eq!(source.association(), Ok(None));
    for _ in 0..16 {
        if native.advance_deck_retirement(id, Fast).unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.inspect_deck(inspect, Fast), Err(mapping::Error::Gone));
    inspect.release().unwrap();
    deck_authority::settle(nest, owner.id(), deck_supply);
    assert_eq!(page.store.locate(page.allocation), Ok(None));
    assert_eq!(tree.allowance.balance(), Ok(before));
    metal::boot::treaty::write(
        "PASS nest-requester stopped=1 scoped-bind=1 real-install=1 unbind=1 stale=1 close-during-publish=1 original-refund=1\n",
    );
}
