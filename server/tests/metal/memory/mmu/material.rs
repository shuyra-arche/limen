//! Actual Cell material under the original table and RAM protection.

use core::mem::MaybeUninit;
use metal::memory::mmu::treaty::TableMaterial;
use std::boxed::Box;

use metal::model::{Alignment, ByteLength, PhysicalRange};
use {
    crate::{
        basis::{
            material::{
                CellStorage, Error as CellError,
                table::{CellPage, MaterialError, publish},
            },
            pend::initial::{Handle, Initial as InitialPend, InitialSpend},
        },
        entry::boot::{
            Boot, Regions,
            tests::{describe, image, organization::retired, range},
        },
        utils::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, Config, Initial,
                LookupObservation, MappedStorage, RamPurpose, Request, Search,
            },
            sync::treaty::{TurnMode::Fast, TurnWorkspace},
        },
    },
    metal::{
        boot::handoff::Descriptions,
        firmware::treaty::map::FirmwareMap,
        memory::{
            access::treaty::ram::MappedRange,
            mmu::{
                internal::{InternalFormat, riscv64::format::Format},
                table::{TableError, TableId, TableStore},
            },
        },
    },
};

const PAGE: u64 = 4096;
const BASE: u64 = 0x100_000;

#[repr(align(8))]
struct Descriptors([u8; 40]);

#[repr(align(4096))]
struct Backing<const N: usize>([MaybeUninit<u8>; N]);

type Table = TableStore<CellPage, InternalFormat>;

struct Page {
    table: &'static Table,
    slot: &'static CellStorage,
    id: TableId,
    allocation: AllocationId,
    address: usize,
}

fn pages(first: u64, last: u64) -> PhysicalRange {
    range(BASE + first * PAGE, BASE + last * PAGE)
}

fn with_pages(check: impl FnOnce(&Allowance, Handle)) {
    let mut descriptors = Descriptors([0; 40]);
    describe(&mut descriptors.0, 7, BASE, 13, 8);
    let map = FirmwareMap::new(&descriptors.0, 40, 1, 1).unwrap();
    let descriptions = Descriptions::new();
    let boot = Boot::new(0, image(), Some(map), &descriptions);
    let exclusions = boot.exclusions_for(image(), image());
    let evidence = retired(pages(0, 13));
    let mut scratch = [None; 3];
    let mut regions = Regions::organize(
        &boot,
        &exclusions,
        ByteLength::new(PAGE),
        Some(&evidence),
        &mut scratch,
    )
    .unwrap();
    let backing = Box::leak(Box::new(Backing([MaybeUninit::uninit(); 8192])));
    // The fixture owns this permanent metadata mapping and every supplied byte.
    let mut mapping = Some(unsafe { MappedRange::new(pages(4, 6), &mut backing.0) }.unwrap());
    let config = Config {
        granule: ByteLength::new(PAGE),
        maximum: ByteLength::new(16 * PAGE),
        regions: 3,
        grains: 16,
        roots: 8,
        allocations: 4,
        returns: 6,
        allowances: 2,
        edits: 128,
    };
    let mut allowance = None;
    let mut initial = None;
    unsafe {
        regions.allocator(
            &mut mapping,
            config,
            8 * PAGE,
            &mut allowance,
            &mut [Initial::new(pages(0, 3), &mut initial)],
        )
    }
    .unwrap();
    let allowance = allowance.unwrap();
    let issuing = Box::leak(Box::new(InitialSpend::for_page_tables()));
    let mut spending = None;
    let mut closing = None;
    unsafe {
        issuing.publish_initial(
            &allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let balance = allowance.balance().unwrap();
    check(&allowance, spending);
    assert_eq!(allowance.balance(), Ok(balance));
    closing.unwrap().revoke().unwrap();
    spending.release().unwrap();
}

fn prepared_page(allowance: &Allowance, spending: Handle) -> Page {
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(6, 13),
        None,
        RamPurpose::PageTable,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 3];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("fixture has a table page"),
        }
    };
    let construction = Box::leak(Box::new(AllocationConstruction::new()));
    let allocation = spending.reserve(candidate, construction, Fast).unwrap();
    assert_eq!(spending.issue(construction, Fast), Ok(allocation));
    let mut material = None;
    unsafe { construction.take(&mut material) }.unwrap();
    let material = material.unwrap();
    let backing = Box::leak(Box::new(Backing([MaybeUninit::uninit(); PAGE as usize])));
    let address = backing.0.as_ptr().addr();
    // Only this fixture uses the real backing for this exact issued allocation.
    let mapping = unsafe { MappedRange::new(material.physical(), &mut backing.0) }.unwrap();
    let storage = unsafe { MappedStorage::prepare(material, mapping) }
        .ok()
        .unwrap();
    let slot = Box::leak(Box::new(CellStorage::for_table()));
    let table = Box::leak(Box::new(
        metal_riscv64::mmu::format::internal(Format::Sv39).root(),
    ));
    let id = publish(table, slot, spending, storage, Fast).ok().unwrap();
    Page {
        table,
        slot,
        id,
        allocation,
        address,
    }
}

fn page(allowance: &Allowance, spending: Handle) -> Page {
    let page = prepared_page(allowance, spending);
    page.table.prepare(page.id, Fast).unwrap();
    page.table.accept(page.id, Fast).unwrap();
    page.table.initialize(page.id, Fast).unwrap();
    page
}

fn return_page(page: Page) {
    let mut material = None;
    // No walker or competing reference ever uses these private table pages.
    unsafe { page.table.retire_private(page.id, &mut material, Fast) }.unwrap();
    assert_eq!(page.table.locate(page.allocation), Ok(None));
    assert_eq!(page.table.material(page.id), Err(TableError::State));
    let mut receipt = None;
    // This receiver retains the original return until refund and acknowledgement.
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, page.allocation);
    receipt.acknowledge().unwrap();
}

#[test]
fn shut_private_preparation_preserves_the_original_return() {
    with_pages(|allowance, spending| {
        for prepared in [false, true] {
            let page = prepared_page(allowance, spending);
            let original = page.table.material(page.id).unwrap();
            if prepared {
                page.table.prepare(page.id, Fast).unwrap();
                page.table.prepare(page.id, Fast).unwrap();
            }
            page.table.shut(page.id).unwrap();
            page.table.shut(page.id).unwrap();
            assert_eq!(
                page.table.prepare(page.id, Fast),
                Err(TableError::Material(MaterialError::Cell(CellError::Shut)))
            );
            assert_eq!(
                page.table.accept(page.id, Fast),
                Err(TableError::Material(MaterialError::Cell(CellError::Shut)))
            );
            assert_eq!(page.table.material(page.id), Ok(original));
            assert_eq!(page.table.locate(page.allocation), Ok(Some(page.id)));
            assert_eq!(page.table.initialize(page.id, Fast), Err(TableError::State));
            return_page(page);
        }
    });
}

fn with_material(
    page: &Page,
    operation: impl FnOnce(&CellPage, &mut super::PageTurn<'_>) -> Result<(), TableError<MaterialError>>,
) -> Result<(), TableError<MaterialError>> {
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    page.table.plan_publication(&mut plan);
    CellPage::plan(page.slot, &mut plan);
    plan.acquire(Fast, |held| {
        let (material, mut turn) =
            unsafe { page.table.private_material_in(page.id, page.slot, held) }?;
        operation(material, &mut turn)
    })
    .unwrap()
}

#[test]
fn one_whole_page_access_requires_its_preparation_and_original_node() {
    with_pages(|allowance, spending| {
        let original = prepared_page(allowance, spending);
        let other = prepared_page(allowance, spending);
        let id = original.id;
        let info = original.table.material(id).unwrap();
        assert_eq!(original.table.accept(id, Fast), Err(TableError::State));
        assert_eq!(original.table.material(id), Ok(info));
        original.table.prepare(id, Fast).unwrap();
        original.table.prepare(id, Fast).unwrap();
        original.table.accept(id, Fast).unwrap();
        original.table.accept(id, Fast).unwrap();
        assert_eq!(original.table.shut(id), Err(TableError::State));
        original.table.initialize(id, Fast).unwrap();

        with_material(&original, |page, held| {
            // Same generation in another TableStore cannot retire this page.
            assert_eq!(id.generation(), other.id.generation());
            assert_ne!(id.scope(), other.id.scope());
            assert_eq!(
                page.cell.retire_private(&mut held.0, other.id, true).err(),
                Some(CellError::Scope)
            );
            assert_eq!(
                page.cell.retire_private(&mut held.0, id, false).err(),
                Some(CellError::Scope)
            );
            let bytes = page.bytes(held).unwrap();
            assert_eq!(bytes.len(), PAGE as usize);
            assert_eq!(bytes.as_ptr().addr(), original.address);
            Ok(())
        })
        .unwrap();
        return_page(original);
        return_page(other);
    });
}

#[test]
fn live_material_retains_the_original_page_and_excludes_private_access() {
    with_pages(|allowance, spending| {
        let original = page(allowance, spending);
        with_material(&original, |material, held| {
            // The real RAM and both original owners remain protected by
            // this joint Turn. There is no walker or conflicting reference.
            assert_eq!(
                unsafe { material.live(held) }.err(),
                Some(MaterialError::Cell(CellError::Access))
            );
            material.bytes(held).unwrap()[37].write(0xa5);
            material.freeze(held).unwrap();
            let live = unsafe { material.live(held) }.unwrap();
            assert_eq!(live.len(), PAGE as usize);
            assert_eq!(live.cast::<u8>().as_ptr().addr(), original.address);
            assert_eq!(unsafe { live.cast::<u8>().as_ptr().add(37).read() }, 0xa5);
            assert_eq!(
                material.bytes(held).err(),
                Some(MaterialError::Cell(CellError::Access))
            );
            // The retained pointer has no remaining use before exclusive
            // access resumes; no hardware traversal was ever admitted.
            unsafe { material.thaw(held) }.unwrap();
            assert_eq!(
                unsafe { material.live(held) }.err(),
                Some(MaterialError::Cell(CellError::Access))
            );
            assert_eq!(
                unsafe { material.bytes(held).unwrap()[37].assume_init() },
                0xa5
            );
            Ok(())
        })
        .unwrap();
        return_page(original);
    });
}

#[test]
fn live_material_rejects_another_cells_turn() {
    with_pages(|allowance, spending| {
        let original = page(allowance, spending);
        let other = page(allowance, spending);
        with_material(&original, |material, held| {
            material.freeze(held).map_err(TableError::Material)
        })
        .unwrap();

        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        original.table.plan_publication(&mut plan);
        CellPage::plan(original.slot, &mut plan);
        CellPage::plan(other.slot, &mut plan);
        plan.acquire(Fast, |held| {
            let (material, mut foreign) = unsafe {
                original
                    .table
                    .private_material_in(original.id, other.slot, held)
            }
            .unwrap();
            // All three original locks are held, including the retained page's
            // own Cell. The unrelated Cell Turn grants no access to that page.
            assert_eq!(
                unsafe { material.live(&mut foreign) }.err(),
                Some(MaterialError::Cell(CellError::Scope))
            );
        })
        .unwrap();

        with_material(&original, |material, held| {
            // The failed foreign Turn did not disturb the retained page.
            let live = unsafe { material.live(held) }.unwrap();
            assert_eq!(live.cast::<u8>().as_ptr().addr(), original.address);
            unsafe { material.thaw(held) }.unwrap();
            Ok(())
        })
        .unwrap();
        return_page(original);
        return_page(other);
    });
}
