//! Protected Start and Kernel stack backing. The early owner supplies a single short access.
//! All later writes use the original Cell through a temporary private View.
use crate::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published},
        cell::{
            CellId, CellObject, CellPermit, CellReturn, CellStorage, PreparedCell, Rights,
            UseReceiver, UseRequest, UseStorage,
        },
        nest::{SpanId, ViewId, ViewProgress},
        pend::{
            BranchRevoker, HoldingAccess, HoldingSlot, PendId, PendPool, RecordCursor,
            RecordDiscovery, RootSupply,
            initial::{Handle, Initial, InitialSpend, Revoker},
        },
    },
    cross::custody::internal::Custody,
    utils::{
        allocator::treaty::{
            AllocationConstruction, AllocationId, Allowance, LookupObservation, MappedStorage,
        },
        sync::treaty::TurnMode::Fast,
    },
};
use core::{mem::MaybeUninit, ptr, slice};
use metal::{
    memory::access::treaty::ram::MappedRange,
    model::{Alignment, ByteOffset, ByteRange, InternalAddress, PhysicalRange},
};

pub struct Storage {
    cage: CageStorage,
    object: ObjectSlot<CellObject>,
    exit: CellReturn,
    uses: UseStorage<1>,
    slot: MaybeUninit<CellStorage>,
    holding: HoldingSlot<CellPermit>,
    receiver: UseReceiver,
    issue: MaybeUninit<InitialSpend>,
    build: AllocationConstruction,
}
impl Storage {
    pub const fn new() -> Self {
        Self {
            cage: CageStorage::new(),
            object: ObjectSlot::new(),
            exit: CellReturn::new(),
            uses: UseStorage::new(),
            slot: MaybeUninit::uninit(),
            holding: HoldingSlot::new(),
            receiver: UseReceiver::new(),
            issue: MaybeUninit::uninit(),
            build: AllocationConstruction::new(),
        }
    }
    /// # Safety
    /// The caller supplies exclusive original RAM access, holds its mapping
    /// until preparation returns and retires it before publication.
    #[inline(never)]
    pub unsafe fn prepare(
        &'static mut self,
        allowance: &'static Allowance,
        range: PhysicalRange,
        mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    ) -> Candidate {
        let alignment = Alignment::new(range.length().get()).unwrap();
        let (mut spending, mut closing) = (None, None);
        let issue = self.issue.write(InitialSpend::for_cells().within(range));
        unsafe {
            issue.publish_initial(
                allowance,
                range.length(),
                alignment,
                Initial {
                    spending: &mut spending,
                    closing: &mut closing,
                },
                Fast,
            )
        }
        .unwrap();
        let handle = spending.unwrap();
        let allocation = handle
            .allocate(
                range,
                alignment,
                &self.build,
                &mut [LookupObservation::EMPTY; 3],
                Fast,
            )
            .unwrap();
        let mut plot = None;
        unsafe { self.build.take(&mut plot) }.unwrap();
        let material = unsafe { MappedStorage::prepare(plot.unwrap(), mapped(range)) }
            .ok()
            .unwrap();
        let slot = self
            .slot
            .write(CellStorage::for_ordinary(&mut self.uses).unwrap());
        let cell = slot
            .prepare_private(handle, material, None, Fast)
            .ok()
            .unwrap();
        Candidate {
            cell,
            origin: Origin {
                range,
                allocation,
                initial: Some((handle, closing.unwrap())),
                cage: &self.cage,
                object: &self.object,
                exit: &self.exit,
                holding: &self.holding,
                receiver: &self.receiver,
            },
        }
    }
}
impl Default for Storage {
    fn default() -> Self {
        Self::new()
    }
}
struct Origin {
    range: PhysicalRange,
    allocation: AllocationId,
    initial: Option<(Handle, Revoker)>,
    cage: &'static CageStorage,
    object: &'static ObjectSlot<CellObject>,
    exit: &'static CellReturn,
    holding: &'static HoldingSlot<CellPermit>,
    receiver: &'static UseReceiver,
}
#[must_use]
pub struct Candidate {
    cell: PreparedCell,
    origin: Origin,
}
#[must_use]
pub struct Writer {
    pages: Pages,
    view: ViewId,
    grant: HoldingAccess<CellPermit>,
    revoke: BranchRevoker,
    address: usize,
}
#[must_use]
pub struct Pages {
    origin: Origin,
    home: CageOwner,
    object: Published<CellObject>,
    id: CellId,
    root: PendId,
    pool: &'static PendPool<CellPermit>,
}
impl Candidate {
    /// # Safety
    /// Original aliases are gone. The private interval is reserved by this
    /// active Custody and its CPU mapping stays exclusive until close.
    #[inline(never)]
    pub unsafe fn open(
        self,
        custody: &mut Custody<'_, '_>,
        reserved: SpanId,
        address: usize,
        pool: &'static PendPool<CellPermit>,
    ) -> Writer {
        let Self { cell, origin } = self;
        let home = origin.cage.create().unwrap();
        let id = cell.id();
        let object = unsafe { cell.confirm_closed() }
            .publish_in(home.directory(), origin.object, origin.exit, Fast)
            .ok()
            .unwrap();
        let bytes = ByteRange::new(
            ByteOffset::new(0),
            ByteOffset::new(origin.range.length().get()),
        )
        .unwrap();
        let request = UseRequest::for_admitted(
            custody.context(),
            custody.qualification().id(),
            Rights::READ_WRITE,
        );
        let (grant, revoke) = object
            .issue_access(RootSupply::new(pool, origin.holding), bytes, request, Fast)
            .unwrap();
        let access = origin
            .receiver
            .prepare(grant, bytes, request, Fast)
            .unwrap();
        let view = unsafe {
            custody.map(
                reserved,
                InternalAddress::new(address as u64),
                origin.receiver,
                access,
                Fast,
            )
        }
        .unwrap();
        while unsafe { custody.advance_projection(view, Fast) }.unwrap() != ViewProgress::Active {}
        let pages = Pages {
            origin,
            home,
            object,
            id,
            root: grant.pend_id(),
            pool,
        };
        Writer {
            pages,
            view,
            grant,
            revoke,
            address,
        }
    }
}
impl Writer {
    /// # Safety
    /// Keep the exact Kernel View exclusive for this pool through withdrawal.
    pub unsafe fn supply_stack<const N: usize>(
        self,
        custody: &Custody<'_, '_>,
        stacks: &mut crate::basis::unit::Stacks<N>,
        index: usize,
    ) -> Result<MappedStack, Self> {
        let Ok(range) = custody.resident_stack_range(self.view, Fast) else {
            return Err(self);
        };
        if !unsafe { stacks.supply_mapping(index, self.view, range) } {
            return Err(self);
        }
        Ok(MappedStack {
            writer: self,
            index,
        })
    }
    /// # Safety
    /// The active Kernel View and its guard remain exclusively assigned to
    /// this pool through every lease until successful withdrawal.
    pub unsafe fn attach_stack(
        self,
        custody: &Custody<'_, '_>,
        units: &crate::cross::continuation::UnitPool,
        index: usize,
    ) -> Result<MappedStack, Self> {
        let Ok(range) = custody.resident_stack_range(self.view, Fast) else {
            return Err(self);
        };
        if units.map_stack(index, self.view, range).is_err() {
            return Err(self);
        }
        Ok(MappedStack {
            writer: self,
            index,
        })
    }

    /// # Safety
    /// The original Kernel root and its exclusive View must still be current.
    pub unsafe fn bytes(&mut self) -> &mut [u8] {
        unsafe {
            slice::from_raw_parts_mut(
                ptr::with_exposed_provenance_mut(self.address),
                self.pages.origin.range.length().as_usize().unwrap(),
            )
        }
    }
    /// # Safety
    /// All byte accesses ended and this is the original active Kernel root.
    pub unsafe fn close(self, custody: &mut Custody<'_, '_>) -> Pages {
        custody.nest().begin_unmap(self.view.mapping()).unwrap();
        while unsafe { custody.advance_projection(self.view, Fast) }.unwrap()
            != ViewProgress::Removed
        {}
        self.revoke.revoke().unwrap();
        self.grant.release().unwrap();
        assert!(self.grant.release().is_err());
        assert!(self.pages.origin.receiver.observe().unwrap().is_none());
        self.pages
    }
}
impl Pages {
    pub fn range(&self) -> PhysicalRange {
        self.origin.range
    }
    /// # Safety
    /// The actual target root and all other CPU/device aliases are retired.
    #[inline(never)]
    pub unsafe fn refund(self) -> (AllocationId, crate::utils::allocator::treaty::ReturnReceipt) {
        let Self {
            origin,
            home,
            object,
            id,
            root,
            pool,
        } = self;
        object.revoke(Fast).unwrap();
        while object.advance(Fast).unwrap() != ObjectProgress::Detached {}
        let returned = origin.object.returned().unwrap().unwrap();
        returned.take().unwrap().release(Fast).ok().unwrap();
        let mut cursor = RecordCursor::default();
        loop {
            match object.discover_root(pool, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) => {
                    assert_eq!(record.pend_id(), root);
                    record.reclaim(Fast).unwrap();
                    break;
                }
                RecordDiscovery::More => (),
                RecordDiscovery::End => panic!("missing Cell authorization"),
            }
        }
        returned.retire(Fast).unwrap();
        let mut retired = None;
        unsafe { origin.exit.retire(id, &mut retired, Fast) }.unwrap();

        let mut receipt = None;
        unsafe { retired.unwrap().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        let done = receipt.finish(Fast).unwrap();
        assert_eq!(done.allocation, origin.allocation);
        assert_eq!(done.physical, origin.range);
        receipt.acknowledge().unwrap();
        if let Some((handle, closing)) = origin.initial {
            closing.revoke().unwrap();
            handle.release().unwrap();
        }
        home.begin_close().unwrap();
        while home.advance_close(Fast).unwrap() != CloseProgress::Retired {}
        (done.allocation, receipt)
    }
}

use crate::basis::cell::table::CellPage;
use crate::utils::allocator::treaty::{CellBudget, Plot};
use metal::memory::mmu::internal::{Translation, TranslationPhase};

#[derive(Debug)]
pub enum Failure {
    Allocation(crate::utils::allocator::treaty::Error),
    Nest(crate::basis::nest::Error),
    Cell(crate::basis::cell::Error),
    State,
}

/// One original ordinary attempt, including partial native edits. There is
/// no CPU borrow until the last leaf is confirmed. Successful preparation
/// cannot escape the attempt while an original leaf still exists.
#[must_use]
pub struct Construction {
    budget: &'static CellBudget,
    span: SpanId,
    address: usize,
    build: &'static AllocationConstruction,
    slot: &'static CellStorage,
    allocation: Option<AllocationId>,
    plot: Option<Plot>,
    translation: Option<Translation<CellPage>>,
    cell: Option<PreparedCell>,
    cage: &'static CageStorage,
    object: &'static ObjectSlot<CellObject>,
    exit: &'static CellReturn,
    holding: &'static HoldingSlot<CellPermit>,
    receiver: &'static UseReceiver,
    done: bool,
}
impl Storage {
    pub fn ordinary(
        &'static mut self,
        budget: &'static CellBudget,
        span: SpanId,
        address: usize,
    ) -> Result<Construction, Failure> {
        let slot = self
            .slot
            .write(CellStorage::for_ordinary(&mut self.uses).map_err(Failure::Cell)?);
        Ok(Construction {
            budget,
            span,
            address,
            build: &self.build,
            slot,
            allocation: None,
            plot: None,
            translation: None,
            cell: None,
            cage: &self.cage,
            object: &self.object,
            exit: &self.exit,
            holding: &self.holding,
            receiver: &self.receiver,
            done: false,
        })
    }
}
impl Construction {
    /// # Safety
    /// Keep this original Kernel Private span and installed local owner
    /// exclusive across retries. No other native access to the Plot exists.
    #[inline(never)]
    pub unsafe fn prepare(&mut self, home: &mut Custody<'_, '_>) -> Result<Candidate, Failure> {
        use crate::basis::nest::Error;
        if self.done {
            return Err(Failure::State);
        }
        if self.allocation.is_none() {
            self.allocation = Some(
                self.budget
                    .allocate(self.build, &mut [LookupObservation::EMPTY; 3])
                    .map_err(Failure::Allocation)?,
            );
        }
        if self.cell.is_none() {
            if self.plot.is_none() {
                unsafe { self.build.take(&mut self.plot) }.map_err(Failure::Allocation)?;
            }
            if self.translation.is_none() {
                self.translation = Some(
                    home.prepare_construction(
                        self.span,
                        InternalAddress::new(self.address as u64),
                        self.plot.as_ref().ok_or(Failure::State)?,
                    )
                    .map_err(Failure::Nest)?,
                );
            }
            let tx = self.translation.as_mut().ok_or(Failure::State)?;
            while tx.phase() != TranslationPhase::Active {
                unsafe { home.payload.root.install_translation(tx, Fast) }
                    .map_err(|e| Failure::Nest(Error::from(e)))?;
            }
            let range = tx.physical();
            let len = range.length().as_usize().ok_or(Failure::State)?;
            let bytes = unsafe {
                slice::from_raw_parts_mut(ptr::with_exposed_provenance_mut(self.address), len)
            };
            let mapped = unsafe { MappedRange::new(range, bytes) }.map_err(|_| Failure::State)?;
            let plot = self.plot.take().ok_or(Failure::State)?;
            let material =
                unsafe { MappedStorage::prepare(plot, mapped) }.map_err(|(plot, _, error)| {
                    self.plot = Some(plot);
                    Failure::Allocation(error)
                })?;
            self.cell = Some(
                self.slot
                    .prepare_allocated(self.budget, material, Fast)
                    .map_err(|(original, error)| {
                        self.plot = Some(original.into_parts().0);
                        Failure::Cell(error)
                    })?,
            );
        }
        let tx = self.translation.as_mut().ok_or(Failure::State)?;
        while tx.phase() != TranslationPhase::Removed {
            unsafe { home.payload.root.remove_translation(tx, Fast) }
                .map_err(|e| Failure::Nest(Error::from(e)))?;
        }
        self.done = true;
        Ok(Candidate {
            cell: self.cell.take().ok_or(Failure::State)?,
            origin: Origin {
                range: tx.physical(),
                allocation: self.allocation.ok_or(Failure::State)?,
                initial: None,
                cage: self.cage,
                object: self.object,
                exit: self.exit,
                holding: self.holding,
                receiver: self.receiver,
            },
        })
    }
}
impl Candidate {
    pub fn allocation(&self) -> AllocationId {
        self.origin.allocation
    }
}

/// Holds the sole Writer while its View backs a stack. An occupied slot,
/// a different View generation or the wrong pool cannot return that Writer.
#[must_use]
pub struct MappedStack {
    writer: Writer,
    index: usize,
}
impl MappedStack {
    pub fn withdraw(self, units: &crate::cross::continuation::UnitPool) -> Result<Writer, Self> {
        if units.unmap_stack(self.index, self.writer.view).is_err() {
            return Err(self);
        }
        Ok(self.writer)
    }
}
