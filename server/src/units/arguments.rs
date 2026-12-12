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
    reissue: AllocationConstruction,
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
            reissue: AllocationConstruction::new(),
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
                handle,
                closing: closing.unwrap(),
                allowance,
                reissue: &self.reissue,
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
    handle: Handle,
    closing: Revoker,
    allowance: &'static Allowance,
    reissue: &'static AllocationConstruction,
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
    /// Dedicate the original private View to the first Kernel continuation.
    ///
    /// # Safety
    /// Retain the original active root, grant and exclusive stack mapping
    /// permanently. Never edit this range or obtain a second byte lease.
    pub unsafe fn supply_stack<const N: usize>(
        &'static mut self,
        custody: &Custody<'_, '_>,
        stacks: &mut crate::basis::unit::Stacks<N>,
    ) -> Result<(), crate::basis::nest::Error> {
        let range = custody.resident_stack_range(self.view, Fast)?;
        if !unsafe { stacks.supply_mapping(self.view, range) } {
            return Err(crate::basis::nest::Error::State);
        }
        Ok(())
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
    pub unsafe fn refund(self) {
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
        let before = origin.allowance.balance().unwrap().occupied().get();
        let mut receipt = None;
        unsafe { retired.unwrap().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        let done = receipt.finish(Fast).unwrap();
        assert_eq!(done.allocation, origin.allocation);
        assert_eq!(done.physical, origin.range);
        receipt.acknowledge().unwrap();
        let balance = origin.allowance.balance().unwrap();
        assert_eq!(
            balance.occupied().get() + done.physical.length().get(),
            before
        );
        let next = origin
            .handle
            .allocate(
                done.physical,
                Alignment::new(done.physical.length().get()).unwrap(),
                origin.reissue,
                &mut [LookupObservation::EMPTY; 3],
                Fast,
            )
            .unwrap();
        assert_ne!(next, origin.allocation);
        assert_eq!(
            receipt.finish(Fast),
            Err(crate::utils::allocator::treaty::Error::Stale)
        );
        assert_eq!(
            receipt.acknowledge(),
            Err(crate::utils::allocator::treaty::Error::Stale)
        );
        let mut plot = None;
        unsafe { origin.reissue.take(&mut plot) }.unwrap();
        origin.closing.revoke().unwrap();
        origin.handle.release().unwrap();
        let mut receipt = None;
        unsafe { plot.unwrap().retire().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        assert_eq!(receipt.finish(Fast).unwrap().allocation, next);
        receipt.acknowledge().unwrap();
        assert_eq!(origin.allowance.balance().unwrap(), balance);
        home.begin_close().unwrap();
        while home.advance_close(Fast).unwrap() != CloseProgress::Retired {}
    }
}
