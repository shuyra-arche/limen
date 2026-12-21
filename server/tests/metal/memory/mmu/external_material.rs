//! The original dedicated Cell, construction and refund for each device table.
use super::memory::mapped;
use crate::ExternalFormat;
use core::mem::MaybeUninit;
use metal::model::{Alignment, ByteLength, ExternalAddress, PhysicalAddress};
use {
    limen_server::{
        basis::{
            material::{
                CellStorage,
                table::{CellPage, publish},
            },
            pend::initial::{Handle, Initial, InitialSpend, Revoker},
        },
        utils::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, LookupObservation, MappedStorage,
                RamPurpose, Request, Search,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::{
        external::table::{Format, Root},
        table::{TableBranch, TableId, TableStore},
    },
};

const PAGE: u64 = 4096;
const LEVELS: usize = 3;
type Table = TableStore<CellPage, ExternalFormat>;
type Link = TableBranch<CellPage, ExternalFormat>;

static SPEND: InitialSpend = InitialSpend::for_page_tables();
static BUILD: [AllocationConstruction; LEVELS] = [const { AllocationConstruction::new() }; LEVELS];
static CELLS: [CellStorage; LEVELS] = [const { CellStorage::for_table() }; LEVELS];
static mut TABLES: [MaybeUninit<Table>; LEVELS] = [const { MaybeUninit::uninit() }; LEVELS];
static mut LINKS: [[Link; 1]; LEVELS] = [const { [Link::EMPTY] }; LEVELS];

pub(super) struct TablePages {
    spending: Handle,
    closing: Revoker,
    pages: [Option<(&'static Table, AllocationId)>; LEVELS],
}

impl TablePages {
    /// Every original table page must have completed its own Cell retirement.
    pub(super) fn settle(self) {
        for (table, original) in self.pages.into_iter().flatten() {
            assert_eq!(table.locate(original), Ok(None));
        }
        self.closing.revoke().unwrap();
        self.spending.release().unwrap();
    }
}

fn page(
    allowance: &Allowance,
    spending: Handle,
    format: ExternalFormat,
    base: PhysicalAddress,
    level: usize,
) -> (&'static Table, TableId, AllocationId) {
    let bytes = ByteLength::new(PAGE);
    let physical = base
        .advance(ByteLength::new(level as u64 * PAGE))
        .unwrap()
        .range(bytes)
        .unwrap();
    let request = Request::new(
        bytes,
        Alignment::new(PAGE).unwrap(),
        physical,
        None,
        RamPurpose::PageTable,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 1];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("dedicated device table page unavailable"),
        }
    };
    assert_eq!(candidate.physical(), physical);
    let construction = &BUILD[level];
    let allocation = spending.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(spending.issue(construction, Fast), Ok(allocation));
    let mut receiver = None;
    unsafe { construction.take(&mut receiver) }.unwrap();
    let material = unsafe { MappedStorage::prepare(receiver.unwrap(), mapped(physical)) }
        .ok()
        .unwrap();

    // Only this image's single boot hart initializes each stable slot once.
    let slot = unsafe { &mut *(&raw mut TABLES).cast::<MaybeUninit<Table>>().add(level) };
    let links = unsafe { &mut *(&raw mut LINKS).cast::<[Link; 1]>().add(level) };
    let table =
        slot.write(Table::for_level(format, level, &mut links[..usize::from(level != 0)]).unwrap());
    let id = publish(table, &CELLS[level], spending, material, Fast)
        .ok()
        .unwrap();
    table.prepare(id, Fast).unwrap();
    table.accept(id, Fast).unwrap();
    table.initialize(id, Fast).unwrap();
    assert_eq!(table.material(id).unwrap().1, physical);
    (table, id, allocation)
}

/// # Safety
/// One invocation on the boot hart. The named table pages are its private,
/// identity-mapped ordinary RAM within the allowance, with the original mapping
/// held through device withdrawal and table refund. Exclude all other accesses.
pub(super) unsafe fn tree(
    allowance: &'static Allowance,
    format: ExternalFormat,
    base: PhysicalAddress,
    iova: ExternalAddress,
) -> (Root<CellPage, ExternalFormat>, TablePages) {
    assert!(base.get().is_multiple_of(PAGE));
    assert!(iova.get().is_multiple_of(PAGE) && format.accepts_iova(iova.get()));
    let levels = format.levels();
    assert!((1..=LEVELS).contains(&levels));
    let mut spending = None;
    let mut closing = None;
    unsafe {
        SPEND.publish_initial(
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
    let mut originals = TablePages {
        spending: spending.unwrap(),
        closing: closing.unwrap(),
        pages: [None; LEVELS],
    };
    let mut previous = None;
    for (level, record) in originals.pages[..levels].iter_mut().enumerate() {
        let (table, id, allocation) = page(allowance, originals.spending, format, base, level);
        *record = Some((table, allocation));
        if let Some((child, child_id)) = previous {
            let index = ((iova.get() >> (12 + level * 9)) & 511) as usize;
            table.link_child(id, index, child, child_id, Fast).unwrap();
        }
        previous = Some((table, id));
    }
    let (root, id) = previous.unwrap();
    let frozen = Root::prepare(root, id, Fast).unwrap();
    assert_eq!(
        frozen.observe_address(Fast).unwrap().physical(),
        root.material(id).unwrap().1.start()
    );
    (frozen, originals)
}
