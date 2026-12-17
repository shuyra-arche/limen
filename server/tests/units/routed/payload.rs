//! Reuse one physical page across successive User Pull scenarios.
//! Separate SELECT and READ supplies let a failed second preflight prove
//! the original head, first grant and receive position are still intact.
use super::super::{EdgePool, PAGE, READ_BASE, SELECT_BASE, mapped, record_supply};
use super::Fast;
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cell::{CellPermit, CellStorage, UseStorage},
        copy::{CloseProgress, MessageId, PayloadSlot, Permit, Queue, QueueId, QueueObservation},
        flat::{FlatPermit, FlatRetirement, FlatStorage, SlotStorage},
        pend::{
            HoldingAccess, Pend, PendPool, RecordCursor, RetirementProgress,
            initial::{Handle, Initial, InitialSpend, Revoker},
        },
    },
    entry::boot::Boot,
    utils::{
        allocator::treaty::{
            AllocationConstruction, AllocationId, Allowance, LookupObservation, MappedStorage,
            pool::{Pool, Reservation, Stable},
        },
        sync::treaty::TurnLock,
    },
};
use metal::model::{Alignment, ByteLength, PhysicalRange};

const LENGTH: usize = 96;
// One failure/replay scenario and one snapshot for every racing pair.
const SNAPSHOTS: usize = 1 + super::race::TRIALS.len();
type Records<P> = Pool<'static, Stable<Pend<P>>>;
type ReadRecord = Stable<Pend<CellPermit>>;
type Reservations = [Option<Reservation<'static, 'static, ReadRecord>>; MAX];
const MAX: usize = PAGE as usize / size_of::<ReadRecord>();

pub(in super::super) struct Grants {
    select: record_supply::Funding<FlatPermit>,
    read: record_supply::Funding<CellPermit>,
}

struct Supplies {
    slot: &'static PayloadSlot,
    select: &'static PendPool<FlatPermit>,
    read: &'static PendPool<CellPermit>,
    selects: &'static Records<FlatPermit>,
    reads: &'static Records<CellPermit>,
    reserved: &'static mut Reservations,
}

impl Supplies {
    fn free(&self) -> [usize; 2] {
        [
            self.selects.capacity().unwrap().free,
            self.reads.capacity().unwrap().free,
        ]
    }
}

struct Prepared {
    supplies: Supplies,
    physical: PhysicalRange,
    // Initial spending positions and construction receivers are one-shot.
    // The page and grant storage return here only after physical refund.
    issues: core::array::IntoIter<(Handle, Revoker, &'static AllocationConstruction), SNAPSHOTS>,
}

// The major provides the original private storage once. Only the peer
// running the User scenario consumes it, while both roots retain its mapping.
static PREPARED: TurnLock<Option<Prepared>> = TurnLock::new(None);

impl Grants {
    /// Called once with the four disjoint grant metadata pages in Bare.
    #[inline(never)]
    pub(in super::super) unsafe fn install(boot: &Boot<'_>, edges: &'static EdgePool) -> Self {
        static mut SELECT: record_supply::Storage<FlatPermit> = record_supply::Storage::new();
        static mut READ: record_supply::Storage<CellPermit> = record_supply::Storage::new();
        Self {
            select: unsafe { (&mut *(&raw mut SELECT)).install(boot, SELECT_BASE, edges) },
            read: unsafe { (&mut *(&raw mut READ)).install(boot, READ_BASE, edges) },
        }
    }

    /// The major owns this ordinary page and the one-shot private positions.
    #[inline(never)]
    pub(in super::super) unsafe fn prepare(&self, allowance: &Allowance, physical: PhysicalRange) {
        static SPEND: [InitialSpend; SNAPSHOTS] = [const { InitialSpend::for_cells() }; SNAPSHOTS];
        static MATERIAL: [AllocationConstruction; SNAPSHOTS] =
            [const { AllocationConstruction::new() }; SNAPSHOTS];
        static mut RESERVED: Reservations = [const { None }; MAX];
        static RETIREMENT: FlatRetirement = FlatRetirement::new();
        static mut SLOTS: SlotStorage<1> = SlotStorage::new();
        static mut ACCESS: UseStorage<1> = UseStorage::new();
        static mut FLAT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
        static mut CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
        static mut SLOT: MaybeUninit<PayloadSlot> = MaybeUninit::uninit();

        let issues = core::array::from_fn(|i| {
            let mut spending = None;
            let mut closing = None;
            unsafe {
                SPEND[i].publish_initial(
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
            (spending.unwrap(), closing.unwrap(), &MATERIAL[i])
        });
        let slot = unsafe {
            let flat =
                (&mut *(&raw mut FLAT)).write(FlatStorage::new(&mut *(&raw mut SLOTS)).unwrap());
            let cell = (&mut *(&raw mut CELL))
                .write(CellStorage::for_general(&mut *(&raw mut ACCESS)).unwrap());
            (&mut *(&raw mut SLOT)).write(PayloadSlot::new(
                flat,
                cell,
                &RETIREMENT,
                self.select.pend,
                self.read.pend,
            ))
        };
        let supplies = Supplies {
            slot,
            select: self.select.pend,
            read: self.read.pend,
            selects: self.select.records,
            reads: self.read.records,
            reserved: unsafe { &mut *(&raw mut RESERVED) },
        };
        let page = Prepared {
            supplies,
            physical,
            issues: issues.into_iter(),
        };
        PREPARED
            .acquire(|s| assert!(s.replace(page).is_none()))
            .unwrap();
    }

    pub(in super::super) fn refund(self) {
        assert!(PREPARED.acquire(|s| s.is_none()).unwrap());
        self.read.refund();
        self.select.refund();
    }
}

pub(super) struct Published {
    queue: &'static Queue<1>,
    id: QueueId,
    push: HoldingAccess<Permit>,
    message: MessageId,
    allocation: AllocationId,
    prepared: Prepared,
    free: [usize; 2],
}

#[inline(never)]
pub(super) fn publish(
    queue: &'static Queue<1>,
    id: QueueId,
    push: HoldingAccess<Permit>,
) -> Published {
    let mut prepared = PREPARED.acquire(Option::take).unwrap().unwrap();
    let (spending, closing, construction) = prepared.issues.next().unwrap();
    let physical = prepared.physical;
    let supplies = &prepared.supplies;
    let allocation = spending
        .allocate(
            physical,
            Alignment::new(PAGE).unwrap(),
            construction,
            &mut [LookupObservation::EMPTY; 3],
            Fast,
        )
        .unwrap();
    let mut plot = None;
    unsafe { construction.take(&mut plot) }.unwrap();
    let material = unsafe { MappedStorage::prepare(plot.unwrap(), mapped(physical)) }
        .ok()
        .unwrap();
    assert_eq!(material.id(), allocation);
    let free = supplies.free();
    assert!(free[0] > 0 && (1..=MAX).contains(&free[1]));
    let reservation = queue.reserve(id, push, LENGTH, Fast).unwrap();
    let bytes: [u8; LENGTH] = core::array::from_fn(|i| (i + 1) as u8);
    let message = queue
        .publish_payload(
            reservation,
            push,
            spending,
            material,
            &bytes,
            supplies.slot,
            Fast,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    closing.revoke().unwrap();
    spending.release().unwrap();
    Published {
        queue,
        id,
        push,
        message,
        allocation,
        prepared,
        free,
    }
}

impl Published {
    pub(super) fn exhaust(&mut self) {
        for hold in &mut self.prepared.supplies.reserved[..self.free[1]] {
            self.prepared.supplies.reads.reserve(hold).unwrap();
        }
        assert_eq!(self.prepared.supplies.free(), [self.free[0], 0]);
    }

    pub(super) fn restore(&mut self) {
        assert_eq!(
            self.queue.peek(self.id, self.push, Fast),
            Ok(QueueObservation::Ready {
                message: self.message,
                length: LENGTH,
            })
        );
        assert_eq!(self.prepared.supplies.free(), [self.free[0], 0]);
        for hold in &mut self.prepared.supplies.reserved[..self.free[1]] {
            hold.take().unwrap().cancel().ok().unwrap();
        }
        assert_eq!(self.prepared.supplies.free(), self.free);
    }

    pub(super) fn queued(&self) {
        assert_eq!(
            self.queue.peek(self.id, self.push, Fast),
            Ok(QueueObservation::Ready {
                message: self.message,
                length: LENGTH
            })
        );
        assert_eq!(self.prepared.supplies.free(), self.free);
        let mut returned = None;
        assert_eq!(
            unsafe {
                self.prepared
                    .supplies
                    .slot
                    .advance_retirement(&mut returned, Fast)
            },
            Err(limen_server::basis::copy::Error::Busy)
        );
        assert!(returned.is_none());
    }

    pub(super) fn delivered(&self) {
        assert_eq!(
            self.queue.peek(self.id, self.push, Fast),
            Ok(QueueObservation::Empty)
        );
        assert_eq!(self.prepared.supplies.free(), self.free.map(|n| n - 1));
        // Both holds are live even after the service has returned the result.
        let mut returned = None;
        assert_eq!(
            unsafe {
                self.prepared
                    .supplies
                    .slot
                    .advance_retirement(&mut returned, Fast)
            },
            Ok(CloseProgress::Pending)
        );
        assert!(returned.is_none());
    }

    #[inline(never)]
    pub(super) fn finish(self, delivered: bool) {
        let mut returned = None;
        assert!((0..12).any(|_| {
            unsafe {
                self.prepared
                    .supplies
                    .slot
                    .advance_retirement(&mut returned, Fast)
            }
            .unwrap()
                == CloseProgress::Retired
        }));
        if delivered {
            reclaim(self.prepared.supplies.select);
            reclaim(self.prepared.supplies.read);
        }
        assert_eq!(self.prepared.supplies.free(), self.free);
        let mut receipt = None;
        unsafe { returned.unwrap().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        let original = receipt.finish(Fast).unwrap();
        assert_eq!(original.allocation, self.allocation);
        assert_eq!(original.physical, self.prepared.physical);
        receipt.acknowledge().unwrap();
        assert!(self.prepared.supplies.reserved.iter().all(Option::is_none));
        if self.prepared.issues.len() != 0 {
            PREPARED
                .acquire(|slot| assert!(slot.replace(self.prepared).is_none()))
                .unwrap();
        }
    }
}

fn reclaim<P: Copy + Send + Sync>(pool: &'static PendPool<P>) {
    let mut cursor = RecordCursor::default();
    assert!(matches!(
        pool.advance_detached_reclamation(&mut cursor, 64).unwrap(),
        RetirementProgress::Reclaimed(_)
    ));
}
