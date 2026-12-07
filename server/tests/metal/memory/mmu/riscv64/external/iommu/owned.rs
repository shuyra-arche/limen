//! Real Cell-backed Sv39 tables for the retained PCI EDU requester.
use super::{Page, iommu, order, pci};
use core::mem::MaybeUninit;
use limen_server::metal::memory::mmu::external::usage::UsagePhase;
use limen_server::{
    basis::{
        cell::{
            CellStorage,
            table::{CellPage, publish},
        },
        pend::initial::{Handle, Initial, InitialSpend},
    },
    entry::boot::Boot,
    metal::{
        memory::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, Config, LookupObservation,
                MappedStorage, RamPurpose, Request, Search,
            },
            mmu::{
                external::iommu::{
                    table::{Root, map_leaf},
                    translation::{Access, Sv39},
                },
                table::{TableBranch, TableError, TableId, TableProgress, TableStore},
            },
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{Alignment, ByteLength, ExternalAddress, PhysicalAddress};

#[path = "../../../../../../entry/boot/material/memory.rs"]
mod memory;
use memory::{extent, mapped, retirement};

const PAGE: u64 = 4096;
const BASE: u64 = 0x8460_0000;
const BACKING: usize = 16;
const PAGES: usize = 32;
const IOVA: u32 = 0x20_0000;
const TAG: u32 = 0xd17e_c711;
type Table = TableStore<CellPage, Sv39>;
type Link = TableBranch<CellPage, Sv39>;
static mut NODES: [MaybeUninit<Table>; 3] = [const { MaybeUninit::uninit() }; 3];
static mut LINKS: [[Link; 1]; 3] = [const { [Link::EMPTY] }; 3];
static BUILD: [AllocationConstruction; 3] = [const { AllocationConstruction::new() }; 3];
static CELLS: [CellStorage; 3] = [const { CellStorage::for_table() }; 3];
static SPEND: InitialSpend = InitialSpend::for_page_tables();
static mut DATA: Page = Page([0; 512]);

fn page(
    level: usize,
    format: Sv39,
    allowance: &Allowance,
    handle: Handle,
) -> (&'static Table, TableId, AllocationId) {
    let start = BASE + (BACKING + level) as u64 * PAGE;
    let range = extent(start, start + PAGE);
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        range,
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
            Search::Candidate(value) => break value,
            Search::NoRange => panic!("missing reserved IOMMU table page"),
        }
    };
    assert_eq!(candidate.physical(), range);
    let construction = &BUILD[level];
    let allocation = handle.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(handle.issue(construction, Fast), Ok(allocation));
    let mut receiver = None;
    unsafe { construction.take(&mut receiver) }.unwrap();
    let material = unsafe { MappedStorage::prepare(receiver.take().unwrap(), mapped(range)) }
        .ok()
        .unwrap();
    // Each stable slot is initialized exactly once in this single-hart guest.
    let slot = unsafe { &mut *(&raw mut NODES).cast::<MaybeUninit<Table>>().add(level) };
    let links = unsafe { &mut *(&raw mut LINKS).cast::<[Link; 1]>().add(level) };
    let table =
        slot.write(Table::for_level(format, level, &mut links[..usize::from(level != 0)]).unwrap());
    let id = publish(table, &CELLS[level], handle, material, Fast)
        .ok()
        .unwrap();
    table.prepare(id, Fast).unwrap();
    table.accept(id, Fast).unwrap();
    table.initialize(id, Fast).unwrap();
    assert_eq!(table.material(id).unwrap().1, range);
    (table, id, allocation)
}

pub(super) fn check(
    boot: &Boot<'_>,
    controller: &mut iommu::Controller<'_>,
    endpoint: &mut pci::Edu,
) {
    // Both exclusive EDU functions are stopped and their original synchronous
    // transfers completed. The dedicated RAM was never mapped by either.
    assert!(!endpoint.source.enabled().unwrap());
    let range = extent(BASE, BASE + PAGES as u64 * PAGE);
    let evidence = retirement(boot, range);
    let mut storage = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut storage)
        .unwrap();
    assert!(regions.entries().map(|r| r.physical).eq([range]));
    let mut allowance = None;
    unsafe {
        regions.allocator(
            &mut Some(mapped(extent(BASE, BASE + BACKING as u64 * PAGE))),
            Config {
                granule: ByteLength::new(PAGE),
                maximum: range.length(),
                regions: 1,
                grains: PAGES,
                roots: 8,
                allocations: 3,
                returns: 3,
                allowances: 1,
                // Two passes across up to eight roots and both boundaries.
                edits: 2 * 8 + 8 * PAGES.ilog2() as usize,
            },
            3 * PAGE,
            &mut allowance,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    let allowance = allowance.as_ref().unwrap();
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
    let original = allowance.balance().unwrap();
    let format = Sv39::from_profile(controller.profile()).unwrap();
    let pages = [0, 1, 2].map(|level| page(level, format, allowance, spending.unwrap()));
    let [(leaf, l, _), (middle, m, _), (root, r, _)] = pages;
    let word = (&raw mut DATA).cast::<u32>();
    let physical = PhysicalAddress::new(word.addr() as u64);
    unsafe { map_leaf(leaf, l, 1, physical, Access::Read, Fast) }.unwrap();
    assert_eq!(
        unsafe { map_leaf(leaf, l, 1, physical, Access::Read, Fast) },
        Err(TableError::Occupied)
    );
    middle.link_child(m, 1, leaf, l, Fast).unwrap();
    root.link_child(r, 0, middle, m, Fast).unwrap();
    let mut tree = Root::prepare(root, r, Fast).unwrap();
    let address = ExternalAddress::new(u64::from(IOVA));
    let original_leaf = {
        let mut edit = unsafe { tree.edit_idle() };
        for bad in [1, 1 << 38] {
            assert!(matches!(
                unsafe { edit.map_page(ExternalAddress::new(bad), physical, Access::Read, Fast) },
                Err(TableError::Layout)
            ));
        }
        assert!(matches!(
            unsafe { edit.map_page(ExternalAddress::new(0), physical, Access::Read, Fast) },
            Err(TableError::Scope)
        ));
        let leaf = unsafe { edit.map_page(address, physical, Access::ReadWrite, Fast) }.unwrap();
        assert!(matches!(
            unsafe { edit.map_page(address, physical, Access::Read, Fast) },
            Err(TableError::Occupied)
        ));
        leaf
    };
    assert_eq!(tree.id(), r);
    let root_address = tree.observe_address(Fast).unwrap();
    assert_eq!(root_address.physical(), root.material(r).unwrap().1.start());
    assert!(matches!(
        Root::prepare(root, r, Fast),
        Err(TableError::State)
    ));
    assert!(unsafe { map_leaf(leaf, l, 2, physical, Access::ReadWrite, Fast) }.is_err());
    let charged = allowance.balance().unwrap();
    assert_ne!(charged, original);
    order();
    let (tree, error) = unsafe { tree.begin_binding(controller, &root_address, u32::MAX, 9) }
        .err()
        .unwrap();
    assert_eq!(tree.id(), r);
    assert_eq!(error, iommu::Error::Address);
    let mut usage = unsafe { tree.begin_binding(controller, &root_address, endpoint.input(), 9) }
        .ok()
        .unwrap();
    assert!(matches!(usage.phase(), UsagePhase::Publishing(_)));
    assert_eq!(
        unsafe { usage.begin_withdrawal(controller) },
        Err(iommu::Error::Busy)
    );
    let mut usage = usage.into_withdrawn_tree().err().unwrap();
    assert_eq!(
        super::retry(|| usage.observe(controller)),
        UsagePhase::Active
    );
    assert_eq!(controller.binding(endpoint.input()), Some(usage.binding()));
    assert_eq!(usage.tree_id(), r);
    unsafe { endpoint.source.enable() }.unwrap();
    unsafe { word.write_volatile(TAG) };
    order();
    endpoint.transfer(IOVA, false);
    unsafe { word.write_volatile(!TAG) };
    order();
    endpoint.transfer(IOVA + PAGE as u32, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, TAG);
    endpoint.source.stop().unwrap();
    unsafe { usage.begin_withdrawal(controller) }.unwrap();
    assert!(matches!(usage.phase(), UsagePhase::Withdrawing(_)));
    let mut usage = usage.into_withdrawn_tree().err().unwrap();
    assert_eq!(allowance.balance(), Ok(charged));
    for (store, id, allocation) in pages {
        assert_eq!(store.locate(allocation), Ok(Some(id)));
    }
    assert_eq!(
        super::retry(|| usage.observe(controller)),
        UsagePhase::Withdrawn
    );
    let mut tree = usage.into_withdrawn_tree().ok().unwrap();
    assert_eq!(tree.id(), r);
    assert!(!endpoint.source.enabled().unwrap());
    // The retired device directory must deny the same IOVA even with BME set.
    unsafe { word.write_volatile(!TAG) };
    order();
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);
    endpoint.source.stop().unwrap();
    // All original writes and the source have settled. Rebind after removing
    // one leaf and keep the independent read-only alias in place.
    unsafe { tree.edit_idle() }
        .unmap_page(original_leaf, Fast)
        .ok()
        .unwrap();
    order();
    let mut next = unsafe { tree.begin_binding(controller, &root_address, endpoint.input(), 9) }
        .ok()
        .unwrap();
    assert_eq!(
        super::retry(|| next.observe(controller)),
        UsagePhase::Active
    );
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);
    // Capture the source word via the surviving read-only alias. Write it
    // back through a newly installed native write leaf in the next interval.
    endpoint.transfer(IOVA + PAGE as u32, false);
    endpoint.source.stop().unwrap();
    unsafe { next.begin_withdrawal(controller) }.unwrap();
    assert_eq!(
        super::retry(|| next.observe(controller)),
        UsagePhase::Withdrawn
    );
    let mut tree = next.into_withdrawn_tree().ok().unwrap();
    let replacement = unsafe {
        tree.edit_idle()
            .map_page(address, physical, Access::ReadWrite, Fast)
    }
    .unwrap();
    order();
    let mut last = unsafe { tree.begin_binding(controller, &root_address, endpoint.input(), 9) }
        .ok()
        .unwrap();
    assert_eq!(
        super::retry(|| last.observe(controller)),
        UsagePhase::Active
    );
    unsafe {
        word.write_volatile(TAG);
        endpoint.source.enable().unwrap()
    };
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);
    endpoint.source.stop().unwrap();
    unsafe { last.begin_withdrawal(controller) }.unwrap();
    assert_eq!(
        super::retry(|| last.observe(controller)),
        UsagePhase::Withdrawn
    );
    let mut tree = last.into_withdrawn_tree().ok().unwrap();
    unsafe { tree.edit_idle() }
        .unmap_page(replacement, Fast)
        .ok()
        .unwrap();
    super::boot_diagnostic::write(
        "PASS iommu-idle-leaf occupied=1 exact-removal=1 stale-iova-denied=1 peer-read=1 remap=1\n",
    );
    let mut retiring = unsafe { tree.begin_retirement(Fast) }.ok().unwrap();
    while retiring.advance(Fast).unwrap() != TableProgress::Complete {}
    assert_eq!(retiring.advance(Fast), Ok(TableProgress::Complete));
    assert_eq!(allowance.balance(), Ok(original));
    for (store, _, allocation) in pages {
        assert_eq!(store.locate(allocation), Ok(None));
    }
    super::boot_diagnostic::write(
        "PASS iommu-tree-binding rejected-return=1 publish-held=1 withdrawal-held=1 original-tree=1\n",
    );
    super::boot_diagnostic::write(
        "PASS iommu-owned-tree cells=3 frozen=1 dma-rw=1 read-only=1 retained-to-unbind=1 old-iova-blocked=1 exact-refund=3\n",
    );
}
