//! Freeze the supervisor windows before any later table or record issue.
//! Retained extents describe virtual addresses. Private backing describes
//! physical pages, never to be inferred from equal numeric addresses.
use metal::memory::mmu::internal::layout::{Error, Input, Pages, Plan};

/// Every arena that can grow permanent references must already be covered
/// in full. Individually retired temporary aliases are not permanent arenas.
/// The source owner still establishes RAM provenance and retires old paths.
pub fn prepare<'a>(
    input: Input<'a>,
    retained: &[Pages],
    private_backing: &[Pages],
) -> Result<Plan<'a>, Error> {
    for &extent in retained {
        if !input.reserved.iter().any(|r| r.contains(extent))
            && !input.fixed.iter().any(|m| m.virtual_pages.contains(extent))
        {
            return Err(Error::Capacity);
        }
    }
    let plan = Plan::new(input)?;
    for &physical in private_backing {
        plan.exclude_backing(physical)?;
    }
    Ok(plan)
}

use crate::{
    basis::{
        material::{
            CellStorage,
            table::{self, CellPage, TableError},
        },
        pend::{self, initial::Handle},
    },
    utils::{
        allocator::treaty::{
            self as allocator, AllocationConstruction, AllocationId, LookupObservation,
            MappedStorage, Plot,
        },
        sync::treaty::TurnMode::Fast,
    },
};
use metal::{
    memory::{
        access::treaty::ram::MappedRange,
        mmu::{
            internal::{OwnedTable, PAGE_BYTES},
            table::TableId,
        },
    },
    model::{Alignment, PhysicalRange},
};

/// Until publication the original material is returned to its caller.
/// After publication the exact generation is needed to finish or retire it.
#[must_use]
pub enum PageFailure {
    Directory(TableError),
    Spend(pend::Error),
    Issued(AllocationId, allocator::Error),
    Mapping(Plot, MappedRange<'static>, allocator::Error),
    Unpublished(MappedStorage<'static>, TableError),
    Published(TableId, TableError),
}

/// Spend the exact allocation and deliver its initialized CellPage to the
/// original native store. This path also serves reclaimed and User roots.
///
/// # Safety
/// The original owner provides exclusive stable access to the issued
/// page, and retains all construction and exit positions through retirement.
pub unsafe fn table_page(
    handle: Handle,
    range: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    construction: &'static AllocationConstruction,
    cell: &'static CellStorage,
    store: &'static OwnedTable<CellPage>,
    observations: &mut [LookupObservation],
) -> Result<(TableId, AllocationId), PageFailure> {
    let alignment = Alignment::new(PAGE_BYTES).unwrap();
    if range.length().get() != PAGE_BYTES || !range.start().is_aligned(alignment) {
        return Err(PageFailure::Spend(allocator::Error::Range.into()));
    }
    let allocation = handle
        .allocate(range, alignment, construction, observations, Fast)
        .map_err(PageFailure::Spend)?;
    let mut issued = None;
    unsafe { construction.take(&mut issued) }
        .map_err(|error| PageFailure::Issued(allocation, error))?;
    let material =
        unsafe { MappedStorage::prepare(issued.expect("issued allocation"), mapped(range)) }
            .map_err(|(plot, mapping, error)| PageFailure::Mapping(plot, mapping, error))?;
    let id = table::publish(store, cell, handle, material, Fast)
        .map_err(|(material, error)| PageFailure::Unpublished(material, error))?;
    store
        .prepare(id, Fast)
        .and_then(|_| store.accept(id, Fast))
        .and_then(|_| store.initialize(id, Fast))
        .map_err(|error| PageFailure::Published(id, error))?;
    Ok((id, allocation))
}
