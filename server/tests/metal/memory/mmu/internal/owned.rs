//! Common material for the two real four-level owned-root UEFI scenarios.

use core::{mem::MaybeUninit, ptr};
use metal::memory::mmu::table::TableId;

use metal::model::{Alignment, ByteLength, PhysicalRange};
use {
    limen_server::{
        basis::{
            cell::{
                CellStorage,
                table::{CellPage, publish as publish_table_cell},
            },
            pend::{
                self,
                initial::{Initial, InitialSpend, Revoker},
            },
        },
        entry::boot::{Boot, Retirement},
        utils::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, Balance, Config,
                LookupObservation, MappedStorage, Plot, RamPurpose, RegionDescription, Request,
                Search,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::internal::InternalFormat,
};

use super::memory::{extent, mapped};

use metal::memory::mmu::internal::{OwnedBranch, OwnedTable};

type TableStore = OwnedTable<CellPage>;
type TableBranch = OwnedBranch<CellPage>;

pub(super) const PAGES: usize = 18;
const PAGE: u64 = 4096;
const LEVELS: usize = 4;

static SPENDING: InitialSpend = InitialSpend::for_page_tables();
const SPARES: usize = if cfg!(target_arch = "aarch64") { 10 } else { 5 };
static CONSTRUCTION: [AllocationConstruction; LEVELS + SPARES] =
    [const { AllocationConstruction::new() }; LEVELS + SPARES];
static CELLS: [CellStorage; LEVELS + SPARES] =
    [const { CellStorage::for_table() }; LEVELS + SPARES];
static mut BRANCHES: [[TableBranch; 2]; LEVELS] = [const { [TableBranch::EMPTY; 2] }; LEVELS];
static mut SPARE_TABLES: [MaybeUninit<TableStore>; SPARES] =
    [const { MaybeUninit::uninit() }; SPARES];
static mut SPARE_BRANCHES: [[TableBranch; 2]; SPARES] = [const { [TableBranch::EMPTY; 2] }; SPARES];
static mut TABLES: [MaybeUninit<TableStore>; LEVELS] = [const { MaybeUninit::uninit() }; LEVELS];
static mut ALLOWANCE: Option<Allowance> = None;
static mut HANDLE: Option<pend::initial::Handle> = None;
static mut REVOCATION: Option<Revoker> = None;
static mut ALLOCATION: Option<Plot> = None;

unsafe fn make_table(
    store: &'static TableStore,
    allowance: &Allowance,
    handle: pend::initial::Handle,
    slot: usize,
    range: PhysicalRange,
) -> (TableId, AllocationId) {
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        range,
        None,
        RamPurpose::PageTable,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 2];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Candidate(value) => break value,
            Search::Pending => {}
            Search::NoRange => panic!("owned table page is available"),
        }
    };
    assert_eq!(candidate.physical(), range);
    let construction = &CONSTRUCTION[slot];
    let allocation_id = handle.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(handle.issue(construction, Fast), Ok(allocation_id));
    let original = unsafe { &mut *(&raw mut ALLOCATION) };
    unsafe { construction.take(original) }.unwrap();
    // Exact Plot and its independently retained lower CPU mapping.
    let material = unsafe { MappedStorage::prepare(original.take().unwrap(), mapped(range)) }
        .ok()
        .unwrap();
    let id = publish_table_cell(store, &CELLS[slot], handle, material, Fast)
        .ok()
        .unwrap();
    store.prepare(id, Fast).unwrap();
    store.accept(id, Fast).unwrap();
    store.initialize(id, Fast).unwrap();
    assert_eq!(store.locate(allocation_id), Ok(Some(id)));
    (id, allocation_id)
}

#[derive(Clone, Copy)]
pub(super) struct Node {
    pub(super) store: &'static TableStore,
    pub(super) id: TableId,
    pub(super) allocation: AllocationId,
}

pub(super) struct Tree {
    pub(super) nodes: [Node; LEVELS],
    pub(super) spares: [Option<Node>; SPARES],
    pub(super) allowance: &'static Allowance,
    handle: pend::initial::Handle,
    closing: &'static Revoker,
    balance: Balance,
}

impl Tree {
    /// # Safety
    /// The fixture exclusively owns the original qualified RAM and keeps
    /// its real writable identity view throughout construction and use.
    pub(super) unsafe fn prepare(
        boot: &Boot<'_>,
        range: PhysicalRange,
        evidence: &Retirement,
        format: InternalFormat,
        additional_pages: usize,
    ) -> Self {
        unsafe { Self::prepare_with_delayed(boot, range, evidence, format, additional_pages, None) }
    }

    pub(super) unsafe fn prepare_with_delayed(
        boot: &Boot<'_>,
        range: PhysicalRange,
        evidence: &Retirement,
        format: InternalFormat,
        additional_pages: usize,
        delayed: Option<RegionDescription>,
    ) -> Self {
        let pages = LEVELS
            .checked_add(additional_pages)
            .expect("fixture capacity");
        let grains = usize::try_from(range.length().get() / PAGE).unwrap();
        assert!(pages <= grains - 2);
        let start = range.start().get();
        let mut scratch = [None; 1];
        let mut regions = boot
            .regions(ByteLength::new(PAGE), Some(evidence), &mut scratch)
            .unwrap();
        assert!(regions.entries().map(|entry| entry.physical).eq([range]));
        let maximum =
            range.length().get() + delayed.map_or(0, |region| region.physical.length().get());
        let config = Config {
            granule: ByteLength::new(PAGE),
            maximum: ByteLength::new(maximum),
            regions: 1 + usize::from(delayed.is_some()),
            grains: (maximum / PAGE) as usize,
            roots: 8,
            allocations: pages,
            returns: pages,
            allowances: 1,
            edits: 64,
        };
        let backing = extent(start, start + 2 * PAGE);
        let allowance = unsafe { &mut *(&raw mut ALLOWANCE) };
        let source = unsafe {
            regions.allocator(
                &mut Some(mapped(backing)),
                config,
                pages as u64 * PAGE,
                allowance,
                &mut [],
            )
        }
        .unwrap()
        .unwrap();
        let allowance = allowance.as_ref().unwrap();
        assert!(ptr::eq(source, allowance.source()));
        let spending = unsafe { &mut *(&raw mut HANDLE) };
        let closing = unsafe { &mut *(&raw mut REVOCATION) };
        let granule = Alignment::new(PAGE).unwrap();
        unsafe {
            SPENDING.publish_initial(
                allowance,
                ByteLength::new(PAGE),
                granule,
                Initial { spending, closing },
                Fast,
            )
        }
        .unwrap();
        let handle = spending.unwrap();
        let balance = allowance.balance().unwrap();

        let tables = unsafe { &mut *(&raw mut TABLES) };
        let branches = unsafe { &mut *(&raw mut BRANCHES) };
        let mut material = tables.iter_mut().zip(branches).enumerate();
        let nodes: [(&'static TableStore, TableId, AllocationId); LEVELS] =
            core::array::from_fn(|_| {
                let (level, (table, links)) = material.next().expect("one real table page");
                let links = &mut links[..2 * usize::from(level != 0)];
                let store: &'static TableStore =
                    table.write(TableStore::for_level(format, level, links).unwrap());
                let physical = start + (level as u64 + 2) * PAGE;
                let (id, allocation) = unsafe {
                    make_table(
                        store,
                        allowance,
                        handle,
                        level,
                        extent(physical, physical + PAGE),
                    )
                };
                (store, id, allocation)
            });

        Self {
            nodes: nodes.map(|(store, id, allocation)| Node {
                store,
                id,
                allocation,
            }),
            spares: [None; SPARES],
            allowance,
            handle,
            closing: closing.as_ref().unwrap(),
            balance,
        }
    }

    /// Obtain one additional private table page from the same source
    /// before composing the actual missing subtree.
    ///
    /// # Safety
    /// The exact supplied RAM is private, identity mapped and retained
    /// through all native traversal and retirement.
    pub(super) unsafe fn prepare_node(
        &mut self,
        format: InternalFormat,
        level: usize,
        range: PhysicalRange,
    ) -> Node {
        let index = self
            .spares
            .iter()
            .position(Option::is_none)
            .expect("prepaid node");
        // Do not reborrow the enclosing arrays after earlier elements
        // have been published at their stable addresses.
        let table = unsafe {
            &mut *(&raw mut SPARE_TABLES)
                .cast::<MaybeUninit<TableStore>>()
                .add(index)
        };
        let branches = unsafe {
            &mut *(&raw mut SPARE_BRANCHES)
                .cast::<[TableBranch; 2]>()
                .add(index)
        };
        let store = table.write(
            TableStore::for_level(format, level, &mut branches[..2 * usize::from(level != 0)])
                .unwrap(),
        );
        let (id, allocation) =
            unsafe { make_table(store, self.allowance, self.handle, LEVELS + index, range) };
        let node = Node {
            store,
            id,
            allocation,
        };
        self.spares[index] = Some(node);
        node
    }

    /// Indexes from the bottom branch to the root branch.
    pub(super) fn link(&self, indexes: [usize; LEVELS - 1]) {
        for (level, index) in indexes.into_iter().enumerate() {
            let child = self.nodes[level];
            let parent = self.nodes[level + 1];
            parent
                .store
                .link_child(parent.id, index, child.store, child.id, Fast)
                .unwrap();
        }
        assert_eq!(
            self.allowance.balance().unwrap().occupied().get(),
            PAGE * LEVELS as u64
        );
    }

    /// The actual root owner has settled every original node and refund.
    pub(super) fn settle(self) {
        for node in self
            .nodes
            .into_iter()
            .chain(self.spares.into_iter().flatten())
        {
            assert_eq!(node.store.locate(node.allocation), Ok(None));
        }
        assert_eq!(self.allowance.balance(), Ok(self.balance));
        self.closing.revoke().unwrap();
        self.handle.release().unwrap();
    }
}
