//! The initial source and its stable table allotment. Each page position
//! is taken once, even when an issued allocation needs recovery.
use super::{
    Node, Regions, Tree,
    layout::{PageFailure, table_page},
};
use crate::{
    basis::{
        material::{CellStorage, table::CellPage},
        pend::{
            self,
            initial::{Handle, Initial, InitialSpend, Revoker},
        },
    },
    utils::{
        allocator::treaty::{
            AllocationConstruction, Allowance, Error, LookupObservation, RegionDescription,
        },
        sync::treaty::TurnMode::Fast,
    },
};
use core::{mem::MaybeUninit, slice::IterMut};
use metal::{
    memory::{
        access::treaty::ram::MappedRange,
        mmu::internal::{
            InternalFormat, OwnedBranch, OwnedTable, PAGE_BYTES,
            layout::{Mapping as Segment, Pages, Plan},
        },
    },
    model::{Alignment, ByteLength, InternalAddress, PhysicalAddress, PhysicalRange},
};

type Mapping = unsafe fn(PhysicalRange) -> MappedRange<'static>;
const PAGE: ByteLength = ByteLength::new(PAGE_BYTES);

pub struct Arena {
    allowance: Option<Allowance>,
    spending: MaybeUninit<InitialSpend>,
    handle: Option<Handle>,
    closing: Option<Revoker>,
}

pub struct Capacity {
    pub roots: usize,
    pub allocations: usize,
    pub edits: usize,
    pub bytes: u64,
}

impl Arena {
    pub const fn new() -> Self {
        Self {
            allowance: None,
            spending: MaybeUninit::uninit(),
            handle: None,
            closing: None,
        }
    }

    /// Debit only the stable early extents. Delayed regions contribute
    /// directory and return capacity but still require their own Grants.
    /// # Safety
    /// The supplied ranges have exclusive, permanent CPU access and belong
    /// to the original retired RAM. This is the sole initial source issue.
    pub unsafe fn establish<const B: usize>(
        &'static mut self,
        regions: &mut Regions<'_>,
        delayed: &[RegionDescription],
        metadata: PhysicalRange,
        pages: PhysicalRange,
        capacity: Capacity,
        slots: &'static mut [TableStorage<B>],
        mapped: Mapping,
    ) -> Result<Tables<B>, pend::Error> {
        let alignment = Alignment::new(PAGE_BYTES).unwrap();
        let config = regions.budget(
            metadata.start(),
            delayed,
            capacity.roots,
            capacity.allocations,
            capacity.edits,
        )?;
        if metadata.overlaps(pages)
            || ![metadata, pages].iter().all(|r| {
                r.start().is_aligned(alignment)
                    && r.end().is_aligned(alignment)
                    && regions.entries().any(|owner| owner.physical.covers(*r))
            })
        {
            return Err(Error::Range.into());
        }
        if config.layout()?.size() as u64 > metadata.length().get()
            || pages.length().get() / PAGE_BYTES > slots.len() as u64
            || pages.length().get() > capacity.bytes
        {
            return Err(Error::Capacity.into());
        }
        let mut mapping = Some(unsafe { mapped(metadata) });
        unsafe {
            regions.allocator(
                &mut mapping,
                config,
                capacity.bytes,
                &mut self.allowance,
                &mut [],
            )
        }?
        .ok_or(Error::Range)?;
        let allowance = self.allowance.as_ref().ok_or(Error::Receiver)?;
        let spend = self
            .spending
            .write(InitialSpend::for_page_tables().within(pages));
        unsafe {
            spend.publish_initial(
                allowance,
                PAGE,
                alignment,
                Initial {
                    spending: &mut self.handle,
                    closing: &mut self.closing,
                },
                Fast,
            )
        }?;
        Ok(Tables {
            allowance,
            handle: self.handle.ok_or(Error::Receiver)?,
            mapped,
            pages,
            used: 0,
            layout: None,
            slots: slots.iter_mut(),
        })
    }
}

impl Default for Arena {
    fn default() -> Self {
        Self::new()
    }
}

pub struct TableStorage<const B: usize> {
    build: AllocationConstruction,
    cell: CellStorage,
    table: MaybeUninit<OwnedTable<CellPage>>,
    branches: [OwnedBranch<CellPage>; B],
}

impl<const B: usize> TableStorage<B> {
    pub const fn new() -> Self {
        Self {
            build: AllocationConstruction::new(),
            cell: CellStorage::for_table(),
            table: MaybeUninit::uninit(),
            branches: [const { OwnedBranch::EMPTY }; B],
        }
    }

    /// # Safety
    /// Supply the sole stable mapping of this authorized table allocation.
    pub unsafe fn issue(
        &'static mut self,
        handle: Handle,
        format: InternalFormat,
        level: usize,
        range: PhysicalRange,
        mapped: Mapping,
    ) -> Result<Node, PageFailure> {
        let branches = if level == 0 {
            &mut self.branches[..0]
        } else {
            &mut self.branches[..]
        };
        let store = self.table.write(
            OwnedTable::for_level(format, level, branches)
                .ok_or(PageFailure::Spend(Error::Layout.into()))?,
        );
        let (id, _) = unsafe {
            table_page(
                handle,
                range,
                mapped,
                &self.build,
                &self.cell,
                store,
                &mut [LookupObservation::EMPTY; 3],
            )
        }?;
        Ok((store, id))
    }
}
impl<const B: usize> Default for TableStorage<B> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Tables<const B: usize> {
    pub allowance: &'static Allowance,
    handle: Handle,
    mapped: Mapping,
    pages: PhysicalRange,
    used: usize,
    // Standalone native probes have no Shared layout. Major binds this
    // before transferring the supply to the image transition.
    pub(super) layout: Option<(&'static Plan<'static>, Pages)>,
    slots: IterMut<'static, TableStorage<B>>,
}

impl<const B: usize> Tables<B> {
    pub fn used(&self) -> usize {
        self.used
    }
    pub fn remaining(&self) -> usize {
        (self.pages.length().get() / PAGE_BYTES) as usize - self.used
    }

    pub fn issue(&mut self, format: InternalFormat, level: usize) -> Result<Node, PageFailure> {
        let physical = self
            .pages
            .start()
            .advance(ByteLength::new(self.used as u64 * PAGE_BYTES))
            .and_then(|start| start.range(PAGE))
            .filter(|p| self.pages.covers(*p))
            .ok_or(PageFailure::Spend(Error::Capacity.into()))?;
        let slot = self
            .slots
            .next()
            .ok_or(PageFailure::Spend(Error::Capacity.into()))?;
        self.used += 1;
        unsafe { slot.issue(self.handle, format, level, physical, self.mapped) }
    }

    pub fn fund<const N: usize>(&mut self, tree: &mut Tree<N>) -> Result<(), PageFailure> {
        if tree.unpaid() > self.remaining() || tree.fanout() > B {
            return Err(PageFailure::Spend(Error::Capacity.into()));
        }
        let format = tree.format();
        tree.fund(|level, _| self.issue(format, level))
    }

    /// Prepay private paths and keep the subsequent allocation budget
    /// intact. Linking is separate so the owner can inspect private leaves.
    /// # Safety
    /// The original machine mappings and Shared sources must remain
    /// authorized and reachable through their full withdrawal.
    #[inline(never)]
    pub unsafe fn kernel<const N: usize>(
        &mut self,
        tree: &mut Tree<N>,
        private: &[InternalAddress],
        bridge: &[Segment],
        later: usize,
    ) -> Result<(), PageFailure> {
        tree.reserve_kernel(self.layout, private, bridge)
            .map_err(PageFailure::Directory)?;
        if tree
            .count()
            .checked_add(later)
            .is_none_or(|n| n > self.remaining())
        {
            return Err(PageFailure::Spend(Error::Capacity.into()));
        }
        self.fund(tree)?;
        if let Some((plan, _)) = self.layout {
            unsafe { tree.populate(plan) }.map_err(PageFailure::Directory)?;
        }
        for mapping in bridge {
            let pages = mapping.virtual_pages;
            for offset in (0..pages.bytes()).step_by(PAGE_BYTES as usize) {
                let va = InternalAddress::new(pages.start() + offset as u64);
                let pa = PhysicalAddress::new(mapping.physical + offset as u64);
                unsafe { tree.map(va, pa, mapping.access, mapping.memory) }
                    .map_err(PageFailure::Directory)?;
            }
        }
        Ok(())
    }

    /// A private User root needs only its own distinct paths. The caller's
    /// workspace retains each position if funding or linking is refused.
    /// # Safety
    /// The caller supplies the original independent User mappings and
    /// maintains the rights and backing for their complete lifetime.
    #[inline(never)]
    pub unsafe fn user<const N: usize>(
        &mut self,
        tree: &mut Tree<N>,
        leaves: &[(usize, usize, metal::memory::mmu::treaty::LeafAccess)],
    ) -> Result<Node, PageFailure> {
        tree.reserve_user(leaves).map_err(PageFailure::Directory)?;
        self.fund(tree)?;
        unsafe { tree.map_user(leaves) }.map_err(PageFailure::Directory)
    }
}

/// A separate, pre-authorized return position for a retired predecessor.
/// Its range is still unavailable until the original grant is admitted.
pub struct Reclaimed<const B: usize> {
    spend: MaybeUninit<InitialSpend>,
    handle: Option<Handle>,
    closing: Option<Revoker>,
    page: TableStorage<B>,
}
impl<const B: usize> Reclaimed<B> {
    pub const fn new() -> Self {
        Self {
            spend: MaybeUninit::uninit(),
            handle: None,
            closing: None,
            page: TableStorage::new(),
        }
    }
    /// # Safety
    /// Issue once, before Seal, for the exact original predecessor.
    pub unsafe fn reserve(
        &'static mut self,
        allowance: &Allowance,
        range: PhysicalRange,
    ) -> Result<(Handle, &'static mut TableStorage<B>), pend::Error> {
        let spend = self
            .spend
            .write(InitialSpend::for_page_tables().within(range));
        unsafe {
            spend.publish_initial(
                allowance,
                PAGE,
                Alignment::new(PAGE_BYTES).unwrap(),
                Initial {
                    spending: &mut self.handle,
                    closing: &mut self.closing,
                },
                Fast,
            )
        }?;
        Ok((self.handle.ok_or(Error::Receiver)?, &mut self.page))
    }
}
impl<const B: usize> Default for Reclaimed<B> {
    fn default() -> Self {
        Self::new()
    }
}
