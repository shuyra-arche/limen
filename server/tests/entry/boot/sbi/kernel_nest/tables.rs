//! The owned successor uses original allocator allocations, never raw PPNs as material.
use super::{PAGE, extent, mapped, retirement};
use core::mem::MaybeUninit;
use guest::Boot;
use metal::memory::mmu::internal::layout::Path;
use metal::model::{Alignment, ByteLength, InternalAddress, PhysicalAddress, PhysicalRange};
use metal_riscv64::mmu::format::Descriptors;
use {
    limen_server::{
        basis::{
            cell::{
                CellStorage,
                table::{self, CellPage},
            },
            pend::initial::{Handle, Initial, InitialSpend, Revoker},
        },
        entry::boot::{Condition, Retirement},
        utils::{
            allocator::treaty::{
                AllocationConstruction, Allocator, Allowance, Config, LookupObservation,
                MappedStorage, RegionDescription,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::{
        internal::{
            OwnedBranch, OwnedTable, QualifiedRoot, map_leaf, read_private, riscv64::format::Format,
        },
        table::{TableId, TableProgress},
        treaty::{LeafAccess, Memory},
    },
};

pub(super) const FORMAT: Format = Format::Sv39;
const BASE: u64 = 0x8460_0000;
const NODES: usize = 19;
const ROOT_PAGES: u64 = 12;
const PAGES: u64 = ROOT_PAGES + NODES as u64 + 1;
type Store = OwnedTable<CellPage>;
type Branch = OwnedBranch<CellPage>;

static mut SPEND: MaybeUninit<InitialSpend> = MaybeUninit::uninit();
static mut ALLOWANCE: MaybeUninit<Allowance> = MaybeUninit::uninit();
static CELLS: [CellStorage; NODES + 1] = [const { CellStorage::for_table() }; NODES + 1];
static BUILD: [AllocationConstruction; NODES + 1] =
    [const { AllocationConstruction::new() }; NODES + 1];
static mut STORES: [MaybeUninit<Store>; NODES + 1] = [const { MaybeUninit::uninit() }; NODES + 1];
static mut BRANCHES: [[Branch; NODES]; NODES + 1] =
    [const { [const { Branch::EMPTY }; NODES] }; NODES + 1];
static RECYCLE_CELL: CellStorage = CellStorage::for_table();
static RECYCLE_BUILD: AllocationConstruction = AllocationConstruction::new();
static mut RECYCLE_STORE: MaybeUninit<Store> = MaybeUninit::uninit();
static mut RECYCLE_BRANCHES: [Branch; NODES] = [const { Branch::EMPTY }; NODES];

pub(super) fn range() -> PhysicalRange {
    extent(BASE, BASE + PAGES * PAGE)
}

#[derive(Clone, Copy)]
struct Node {
    level: usize,
    prefix: u64,
    table: &'static Store,
    id: TableId,
    physical: PhysicalAddress,
}

pub(super) struct Trees {
    pub(super) allowance: &'static Allowance,
    prepaid: u64,
    handle: Handle,
    closing: Revoker,
    paths: [Option<(usize, u64)>; NODES],
    nodes: [Option<Node>; NODES],
    used: usize,
}

impl Trees {
    pub(super) fn qualify(
        boot: &Boot<'_>,
        early: Option<RegionDescription>,
        scope: PhysicalRange,
    ) -> Self {
        let evidence = retirement(boot, scope);
        let mut descriptions = [None];
        let mut regions = boot
            .regions(ByteLength::new(PAGE), Some(&evidence), &mut descriptions)
            .unwrap();
        assert!(regions.entries().map(|region| region.physical).eq([scope]));
        let delayed = early.map_or(0, |region| {
            region.physical.length().get() / PAGE + super::production::runtime::DIRECT_PAGES
        });
        let pages = scope.length().get() / PAGE;
        let config = Config {
            granule: ByteLength::new(PAGE),
            maximum: ByteLength::new((pages + delayed) * PAGE),
            regions: 1 + 2 * usize::from(early.is_some()),
            grains: (pages + delayed) as usize,
            roots: 24,
            allocations: NODES + 10,
            returns: NODES + 10,
            allowances: 1,
            edits: 256,
        };
        let backing = extent(BASE, BASE + ROOT_PAGES * PAGE);
        assert!(config.layout().unwrap().size().div_ceil(PAGE as usize) <= ROOT_PAGES as usize);
        let mut allowance = None;
        unsafe {
            regions.allocator(
                &mut Some(mapped(backing)),
                config,
                (pages - ROOT_PAGES) * PAGE,
                &mut allowance,
                &mut [],
            )
        }
        .unwrap()
        .unwrap();
        let allowance = unsafe { (&mut *(&raw mut ALLOWANCE)).write(allowance.unwrap()) };
        let spend = unsafe {
            (&mut *(&raw mut SPEND)).write(InitialSpend::for_page_tables().within(range()))
        };
        let mut spending = None;
        let mut closing = None;
        unsafe {
            spend.publish_initial(
                allowance,
                ByteLength::new(PAGE),
                Alignment::new(PAGE).unwrap(),
                Initial {
                    spending: &mut spending,
                    closing: &mut closing,
                },
                Fast,
            )
        }
        .unwrap();
        Self {
            allowance,
            handle: spending.unwrap(),
            closing: closing.unwrap(),
            prepaid: 0,
            paths: [None; NODES],
            nodes: [None; NODES],
            used: 0,
        }
    }

    pub(super) fn account_material(&mut self) {
        assert_eq!(self.used, 0);
        self.prepaid = self.allowance.balance().unwrap().occupied().get();
    }

    fn check_unused(&mut self) {
        let before = self.allowance.balance().unwrap();
        let node = self.allocate(NODES, 2, 0);
        assert_eq!(
            self.allowance.balance().unwrap().occupied().get(),
            before.occupied().get() + PAGE
        );
        let frozen = unsafe { QualifiedRoot::prepare(node.table, node.id, Fast) }.unwrap();
        let mut retirement = frozen.begin_retirement(Fast).ok().unwrap();
        loop {
            if retirement.advance(Fast).unwrap() == TableProgress::Complete {
                break;
            }
        }
        assert_eq!(self.allowance.balance(), Ok(before));
    }

    fn allocate(&self, slot: usize, level: usize, prefix: u64) -> Node {
        allocate(self.handle, slot, level, prefix)
    }

    fn plan(&mut self, va: u64) -> Option<Node> {
        let path = Path::new(
            metal_riscv64::mmu::format::internal(FORMAT),
            InternalAddress::new(va),
        )
        .unwrap();
        let key = (0, path.base(0).unwrap());
        if self.nodes[0].is_some() {
            return Some(
                self.nodes[self
                    .paths
                    .iter()
                    .position(|k| *k == Some(key))
                    .expect("budgeted leaf")]
                .unwrap(),
            );
        }
        for level in 0..path.indices().len() {
            let key = Some((level, path.base(level).unwrap()));
            if !self.paths[..self.used].contains(&key) {
                assert!(self.used < NODES, "table supply");
                self.paths[self.used] = key;
                self.used += 1;
            }
        }
        None
    }

    pub(super) fn materialize(&mut self) {
        let later = usize::from(crate::PRIVATE_STACK_HANDOFF || crate::DISPATCHER_HANDOFF) * 2;
        assert!(self.used + later <= NODES);
        if crate::DISPATCHER_HANDOFF {
            let shared = super::production::runtime::plan()
                .budget(metal_riscv64::mmu::format::internal(FORMAT))
                .unwrap();
            assert!(shared.nodes() <= self.used as u64);
        }
        self.check_unused();
        for i in 0..self.used {
            let (level, base) = self.paths[i].unwrap();
            self.nodes[i] = Some(self.allocate(i, level, base));
        }
    }

    pub(super) fn map(&mut self, va: u64, pa: u64, access: LeafAccess) {
        let Some(leaf) = self.plan(va) else { return };
        let index = FORMAT.index(InternalAddress::new(va), 0).unwrap();
        let physical = PhysicalAddress::new(pa);
        unsafe {
            map_leaf(
                leaf.table,
                leaf.id,
                index,
                physical,
                access,
                Memory::Normal,
                Fast,
            )
        }
        .unwrap();
        assert_eq!(
            read_private(leaf.table, leaf.id, index, Fast).unwrap(),
            FORMAT.leaf(physical, 0, access).unwrap()
        );
    }

    pub(super) fn map_user(&mut self, va: usize, pa: usize, access: LeafAccess) {
        let Some(leaf) = self.plan(va as u64) else {
            return;
        };
        let index = FORMAT.index(InternalAddress::new(va as u64), 0).unwrap();
        let physical = PhysicalAddress::new(pa as u64);
        let owned = physical.range(ByteLength::new(PAGE)).unwrap();
        unsafe {
            metal::memory::mmu::internal::riscv64::map_user_page(
                leaf.table, leaf.id, index, owned, physical, access, Fast,
            )
        }
        .unwrap();
    }

    pub(super) fn identity(&mut self, region: PhysicalRange, access: LeafAccess) {
        assert!(
            region.start().get().is_multiple_of(PAGE) && region.end().get().is_multiple_of(PAGE)
        );
        for page in (region.start().get()..region.end().get()).step_by(PAGE as usize) {
            self.map(page, page, access);
        }
    }

    pub(super) fn finish(self) -> Owner {
        let top = FORMAT.levels() - 1;
        for level in 0..top {
            for node in self
                .nodes
                .iter()
                .flatten()
                .filter(|node| node.level == level)
            {
                let path = Path::new(
                    metal_riscv64::mmu::format::internal(FORMAT),
                    InternalAddress::new(node.prefix),
                )
                .unwrap();
                let parent = self
                    .nodes
                    .iter()
                    .flatten()
                    .find(|p| p.level == level + 1 && Some(p.prefix) == path.base(p.level))
                    .unwrap();
                let index = path.indices()[parent.level];
                parent
                    .table
                    .link_child(parent.id, index, node.table, node.id, Fast)
                    .unwrap();
            }
        }
        let root = self
            .nodes
            .iter()
            .flatten()
            .find(|node| node.level == top)
            .unwrap();
        let retained = unsafe { QualifiedRoot::prepare(root.table, root.id, Fast) }.unwrap();
        let charged = self.prepaid + self.used as u64 * PAGE;
        assert_eq!(self.allowance.balance().unwrap().occupied().get(), charged);
        Owner {
            retained: Some(retained),
            physical: root.physical,
            charged,
            allowance: self.allowance,
            handle: self.handle,
            used: self.used,
            _closing: self.closing,
        }
    }
}

pub(super) struct Owner {
    pub(super) retained: Option<QualifiedRoot<CellPage>>,
    pub(super) physical: PhysicalAddress,
    pub(super) charged: u64,
    pub(super) allowance: &'static Allowance,
    handle: Handle,
    used: usize,
    _closing: Revoker,
}

fn allocate(handle: Handle, slot: usize, level: usize, prefix: u64) -> Node {
    let start = BASE + (ROOT_PAGES + slot as u64) * PAGE;
    let physical = extent(start, start + PAGE);
    let store = unsafe { &mut *(&raw mut STORES).cast::<MaybeUninit<Store>>().add(slot) };
    let branches = unsafe { &mut *(&raw mut BRANCHES).cast::<[Branch; NODES]>().add(slot) };
    let branches = if level == 0 {
        &mut branches[..0]
    } else {
        &mut branches[..]
    };
    let (table, id) = construct(
        handle,
        physical,
        &BUILD[slot],
        &CELLS[slot],
        store.write(
            Store::for_level(
                metal_riscv64::mmu::format::internal(FORMAT),
                level,
                branches,
            )
            .unwrap(),
        ),
    );
    Node {
        level,
        prefix,
        table,
        id,
        physical: physical.start(),
    }
}

fn construct(
    handle: Handle,
    physical: PhysicalRange,
    construction: &'static AllocationConstruction,
    cell: &'static CellStorage,
    table: &'static Store,
) -> (&'static Store, TableId) {
    let mut observations = [LookupObservation::EMPTY; 3];
    let allocation = handle
        .allocate(
            physical,
            Alignment::new(PAGE).unwrap(),
            construction,
            &mut observations,
            Fast,
        )
        .unwrap();
    let mut received = None;
    unsafe { construction.take(&mut received) }.unwrap();
    let material = unsafe { MappedStorage::prepare(received.take().unwrap(), mapped(physical)) }
        .ok()
        .unwrap();
    let id = table::publish(table, cell, handle, material, Fast)
        .ok()
        .unwrap();
    table.prepare(id, Fast).unwrap();
    table.accept(id, Fast).unwrap();
    table.initialize(id, Fast).unwrap();
    assert_eq!(table.locate(allocation), Ok(Some(id)));
    assert_eq!(table.material(id).unwrap().1, physical);
    (table, id)
}

pub(super) struct BootTables {
    source: &'static Allocator,
    handle: Handle,
    description: RegionDescription,
}

impl BootTables {
    /// The original major is on the permanent stack; the minor has yet to
    /// start. The early root's pages are independent of the image and DTB.
    pub(super) fn retire(self, custody: &mut super::private_stack::ResidentCustody) {
        use limen_server::{basis::nest, utils::allocator::treaty::Error};
        use metal::memory::mmu::treaty::SwitchError;

        let Self {
            source,
            handle,
            description,
        } = self;
        let physical = description.physical;
        assert!(
            source
                .regions()
                .all(|(_, region)| !region.physical.overlaps(physical))
        );
        let mut evidence = Retirement::new(physical);
        // Native entry consumed the original borrow of the supply. The
        // permanent dispatcher owns the remaining predecessor obligation.
        unsafe {
            evidence.record(Condition::NoEarlyBorrow);
            assert!(matches!(
                evidence.grant(source, description),
                Err(Error::Range)
            ));
            assert!(matches!(
                custody.retire_boot_predecessor(physical.end()),
                Err(nest::Error::Switch(SwitchError::Scope))
            ));
            custody.retire_boot_predecessor(physical.start()).unwrap();
            assert!(matches!(
                custody.retire_boot_predecessor(physical.start()),
                Err(nest::Error::Switch(SwitchError::Scope))
            ));
            evidence.record(Condition::TranslationRetired);
            assert!(matches!(
                evidence.grant(source, description),
                Err(Error::Range)
            ));
            // The virt fixture never gives this private extent to a device.
            evidence.record(Condition::DevicesIsolated);
        }
        let mut grant = unsafe { evidence.grant(source, description) }.unwrap();
        let region = grant.admit(Fast).unwrap();
        assert_eq!(grant.admit(Fast), Ok(region));
        assert!(
            source
                .regions()
                .filter(|(_, value)| value.physical.overlaps(physical))
                .eq([(region, description)])
        );

        let old_root = extent(physical.start().get(), physical.start().get() + PAGE);
        let table = unsafe { &mut *(&raw mut RECYCLE_STORE) };
        let branches = unsafe { &mut *(&raw mut RECYCLE_BRANCHES) };
        let (table, id) = construct(
            handle,
            old_root,
            &RECYCLE_BUILD,
            &RECYCLE_CELL,
            table.write(
                Store::for_level(metal_riscv64::mmu::format::internal(FORMAT), 2, branches)
                    .unwrap(),
            ),
        );
        // Prove the original physical root now belongs to a fresh owner.
        let _retained = unsafe { QualifiedRoot::prepare(table, id, Fast) }.unwrap();
    }
}

impl Owner {
    pub(super) fn table_pages(&self) -> usize {
        self.used
    }
    pub(super) fn boot_tables(&self, description: RegionDescription) -> BootTables {
        static mut RECYCLE: MaybeUninit<InitialSpend> = MaybeUninit::uninit();
        static mut CLOSE: Option<Revoker> = None;
        let mut spending = None;
        unsafe {
            let spend = (&mut *(&raw mut RECYCLE))
                .write(InitialSpend::for_page_tables().within(description.physical));
            spend
                .publish_initial(
                    self.allowance,
                    ByteLength::new(PAGE),
                    Alignment::new(PAGE).unwrap(),
                    Initial {
                        spending: &mut spending,
                        closing: &mut *(&raw mut CLOSE),
                    },
                    Fast,
                )
                .unwrap();
        }
        BootTables {
            source: self.allowance.source(),
            handle: spending.unwrap(),
            description,
        }
    }

    /// Prepare one still-private branch and its leaf table from the original
    /// allocator. The caller publishes the whole branch through Custody.
    pub(super) fn prepare_path(
        &mut self,
        address: InternalAddress,
    ) -> ((&'static Store, TableId), PhysicalAddress) {
        assert!(self.used + 2 <= NODES);
        let path = Path::new(metal_riscv64::mmu::format::internal(FORMAT), address).unwrap();
        let prefix = path.base(1).unwrap();
        let middle = allocate(self.handle, self.used, 1, prefix);
        let leaf = allocate(self.handle, self.used + 1, 0, path.base(0).unwrap());
        self.used += 2;
        let index = FORMAT.index(address, 1).unwrap();
        middle
            .table
            .link_child(middle.id, index, leaf.table, leaf.id, Fast)
            .unwrap();
        ((middle.table, middle.id), leaf.physical)
    }
}
