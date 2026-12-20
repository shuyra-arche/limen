//! Supply and settle the original root in actual boot-admitted RAM.

use core::{
    mem::MaybeUninit,
    ptr::{self, NonNull},
};
use metal::memory::mmu::internal::read_private;

use metal::model::{Alignment, ByteLength, PhysicalRange};
use {
    limen_server::{
        basis::{
            material::{
                CellStorage,
                table::{CellPage, MaterialError, TableError, publish as publish_table_cell},
            },
            pend::{
                self,
                initial::{Initial, InitialSpend, Revoker},
            },
        },
        entry::boot::Boot,
        utils::{
            allocator::treaty::{
                AllocationConstruction, Allowance, Error, LookupObservation, MappedStorage, Plot,
                RamPurpose, Request, Retired, ReturnReceipt, Search,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::{access::treaty::ram::MappedRange, mmu::internal::InternalFormat},
};

use metal::memory::mmu::internal::OwnedTable;

type TableStore = OwnedTable<CellPage>;

static SPENDING: InitialSpend = InitialSpend::for_page_tables();
static OTHER: InitialSpend = InitialSpend::for_page_tables();
static METADATA_SPENDING: InitialSpend = InitialSpend::new();
static METADATA: AllocationConstruction = AllocationConstruction::new();
static FIRST: AllocationConstruction = AllocationConstruction::new();
static SECOND: AllocationConstruction = AllocationConstruction::new();
static CELL: CellStorage = CellStorage::for_table();
static mut TABLE: MaybeUninit<TableStore> = MaybeUninit::uninit();
static mut RECEIVED: Option<Plot> = None;
static mut RETIRED: Option<Retired> = None;
static mut RECEIPT: Option<ReturnReceipt> = None;
static mut SPEND: Option<pend::initial::Handle> = None;
static mut CLOSE: Option<Revoker> = None;
static mut OTHER_SPEND: Option<pend::initial::Handle> = None;
static mut OTHER_CLOSE: Option<Revoker> = None;
static mut METADATA_SPEND: Option<pend::initial::Handle> = None;
static mut METADATA_CLOSE: Option<Revoker> = None;

#[cfg(target_arch = "riscv64")]
fn format(boot: &Boot<'_>) -> InternalFormat {
    use metal::memory::mmu::internal::riscv64::{
        description::{MaximumMode, RiscvMmu},
        format::Format,
    };
    let cpu = boot.riscv_cpus().cpu(boot.processor() as u64).unwrap();
    let MaximumMode::Paged(mode) = RiscvMmu::describe(&cpu).unwrap().unwrap().maximum() else {
        panic!("no physical table format on the original Hart");
    };
    assert!(mode >= Format::Sv39);
    metal_riscv64::mmu::format::internal(mode)
}

#[cfg(target_arch = "aarch64")]
fn format(_: &Boot<'_>) -> InternalFormat {
    use core::arch::asm;
    use metal::memory::mmu::internal::aarch64::{context::Controls, format::Root};
    use metal_aarch64::mmu::description::{Aarch64Mmu, Qualify};
    let original = unsafe { Controls::current() };
    // Qualify the prospective 4 KiB upper root against this PE's actual
    // capabilities without switching the firmware's retained lower root.
    let features: u64;
    unsafe {
        asm!("mrs {}, ID_AA64MMFR0_EL1", out(reg) features, options(nostack, nomem, preserves_flags));
    }
    let candidate = Controls {
        tcr: (original.tcr & !(0xffbf << 16)) | (0xb510 << 16),
        ..original
    };
    metal_aarch64::mmu::format::internal(
        candidate
            .format(Root::Upper, Aarch64Mmu::describe(features))
            .expect("supported EL1 table format"),
    )
}

#[cfg(target_arch = "x86_64")]
fn format(boot: &Boot<'_>) -> InternalFormat {
    use metal::memory::mmu::internal::x86_64::installation::admit_root;
    let (_, format) =
        unsafe { admit_root(boot.processor()) }.expect("original IA-32e table format");
    metal_x86_64::mmu::format::internal(format)
}

/// The fixture owns the supplied subrange and its live identity view.
pub(super) unsafe fn check(boot: &Boot<'_>, allowance: &Allowance, range: PhysicalRange) {
    assert_eq!(range.length().get(), 4096);
    let table = unsafe { (&mut *(&raw mut TABLE)).write(format(boot).root()) };
    let spending = unsafe { &mut *(&raw mut SPEND) };
    let closing = unsafe { &mut *(&raw mut CLOSE) };
    let other_spending = unsafe { &mut *(&raw mut OTHER_SPEND) };
    let other_closing = unsafe { &mut *(&raw mut OTHER_CLOSE) };
    let metadata_spending = unsafe { &mut *(&raw mut METADATA_SPEND) };
    let metadata_closing = unsafe { &mut *(&raw mut METADATA_CLOSE) };
    for (space, spending, closing) in [
        (&SPENDING, &mut *spending, &mut *closing),
        (&OTHER, &mut *other_spending, &mut *other_closing),
        (
            &METADATA_SPENDING,
            &mut *metadata_spending,
            &mut *metadata_closing,
        ),
    ] {
        unsafe {
            space.publish_initial(
                allowance,
                range.length(),
                Alignment::new(4096).unwrap(),
                Initial { spending, closing },
                Fast,
            )
        }
        .unwrap();
    }
    let spending = spending.unwrap();
    let other_spending = other_spending.unwrap();
    let original = allowance.balance().unwrap();
    let allocation = unsafe { &mut *(&raw mut RECEIVED) };
    let retired = unsafe { &mut *(&raw mut RETIRED) };
    let receipt = unsafe { &mut *(&raw mut RECEIPT) };
    let mut previous = None;
    for (construction, handle, purpose) in [
        (&METADATA, metadata_spending.unwrap(), RamPurpose::Metadata),
        (&FIRST, spending, RamPurpose::PageTable),
        (&SECOND, other_spending, RamPurpose::PageTable),
    ] {
        let request = Request::new(
            ByteLength::new(4096),
            Alignment::new(4096).unwrap(),
            range,
            None,
            purpose,
        )
        .unwrap();
        let mut observations = [LookupObservation::EMPTY; 1];
        let source = allowance.source();
        let mut search = source.lookup(request, None, &mut observations).unwrap();
        let candidate = loop {
            match search.step().unwrap() {
                Search::Pending => {}
                Search::Candidate(candidate) => break candidate,
                Search::NoRange => panic!("the original private page is free"),
            }
        };
        assert_eq!(candidate.physical(), range);
        let id = handle.reserve(candidate, construction, Fast).unwrap();
        assert_eq!(handle.issue(construction, Fast), Ok(id));
        unsafe { construction.take(allocation) }.unwrap();
        let original_pointer = ptr::with_exposed_provenance_mut(range.start().get() as usize);
        let mut mapping =
            unsafe { MappedRange::from_identity(range, NonNull::new(original_pointer).unwrap()) }
                .unwrap();
        for byte in mapping.bytes() {
            byte.write(0xA5);
        }
        let material = unsafe { MappedStorage::prepare(allocation.take().unwrap(), mapping) }
            .ok()
            .unwrap();
        if purpose == RamPurpose::Metadata {
            let (material, error) = publish_table_cell(table, &CELL, handle, material, Fast)
                .err()
                .expect("metadata-only spending cannot publish a table");
            assert_eq!(
                error,
                TableError::Material(MaterialError::Pend(pend::Error::Source(Error::PermitLimit)))
            );
            assert_eq!(table.locate(id), Ok(None));
            assert_eq!(material.id(), id);
            assert_eq!(material.physical(), range);
            let original_allocation = {
                let (allocation, _private_mapping) = material.into_parts();
                allocation
            };
            metadata_closing.as_ref().unwrap().revoke().unwrap();
            handle.release().unwrap();
            // No table was installed or made reachable; the exclusive local
            // mapping ended above, so this material can return directly.
            unsafe { original_allocation.retire().begin_return(receipt) }
                .ok()
                .unwrap();
            let original_receipt = receipt.take().unwrap();
            assert_eq!(original_receipt.finish(Fast).unwrap().allocation, id);
            original_receipt.acknowledge().unwrap();
            assert_eq!(allowance.balance(), Ok(original));
            continue;
        }
        let node = if previous.is_none() {
            let (material, error) =
                publish_table_cell(table, &CELL, other_spending, material, Fast)
                    .err()
                    .unwrap();
            assert_eq!(
                error,
                TableError::Material(MaterialError::Pend(pend::Error::Source(
                    Error::PermitOrigin
                )))
            );
            assert_eq!(material.id(), id);
            publish_table_cell(table, &CELL, handle, material, Fast)
                .ok()
                .unwrap()
        } else {
            publish_table_cell(table, &CELL, handle, material, Fast)
                .ok()
                .unwrap()
        };
        let (cell, physical) = table.material(node).unwrap();
        assert_eq!(table.locate(id), Ok(Some(node)));
        assert_eq!(physical, range);
        assert_eq!(table.initialize(node, Fast), Err(TableError::State));
        assert_eq!(table.accept(node, Fast), Err(TableError::State));
        table.prepare(node, Fast).unwrap();
        table.prepare(node, Fast).unwrap();
        if let Some((old_node, old_cell, old_allocation)) = previous {
            assert_ne!(node, old_node);
            assert_ne!(cell, old_cell);
            assert_ne!(id, old_allocation);
            assert_eq!(table.locate(old_allocation), Ok(None));
            assert_eq!(table.accept(old_node, Fast), Err(TableError::Scope));
            table.shut(node).unwrap();
            table.shut(node).unwrap();
            assert_eq!(
                table.prepare(node, Fast),
                Err(TableError::Material(MaterialError::Cell(
                    limen_server::basis::material::Error::Shut
                )))
            );
            assert_eq!(
                table.accept(node, Fast),
                Err(TableError::Material(MaterialError::Cell(
                    limen_server::basis::material::Error::Shut
                )))
            );
            assert_eq!(table.material(node), Ok((cell, range)));
            assert_eq!(table.locate(id), Ok(Some(node)));
            assert_eq!(table.initialize(node, Fast), Err(TableError::State));
        } else {
            closing.as_ref().unwrap().revoke().unwrap();
            spending.release().unwrap();
            table.accept(node, Fast).unwrap();
            table.accept(node, Fast).unwrap();
            assert_eq!(read_private(table, node, 0, Fast), Err(TableError::State));
            table.initialize(node, Fast).unwrap();
            assert!((0..512).all(|index| read_private(table, node, index, Fast) == Ok(0)));
            assert_eq!(
                read_private(table, node, 512, Fast),
                Err(TableError::Layout)
            );
        }
        unsafe { table.retire_private(node, retired, Fast) }.unwrap();
        assert_eq!(table.material(node), Err(TableError::State));
        assert_eq!(table.locate(id), Ok(None));
        let material = retired.take().unwrap();
        unsafe { material.begin_return(receipt) }.ok().unwrap();
        let original_receipt = receipt.take().unwrap();
        assert_eq!(original_receipt.finish(Fast).unwrap().allocation, id);
        original_receipt.acknowledge().unwrap();
        assert_eq!(allowance.balance(), Ok(original));
        previous = Some((node, cell, id));
    }
    other_closing.as_ref().unwrap().revoke().unwrap();
    other_spending.release().unwrap();
}
