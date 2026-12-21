use super::source::bootstrap;
use core::{
    cell::Cell,
    mem::{MaybeUninit, size_of},
    ptr,
};
use std::vec::Vec;

use {
    crate::{
        entry::boot::tests::range,
        utils::{
            allocator::treaty::{
                Allowance, Config, Initial, MappedStorage, Plot,
                pool::{
                    Capacity, Error, Geometry, GroupSlot, Pool, REFERENCE_LIMIT, ReleaseCursor,
                    ReleaseProgress, Retirement, Stable, StableKey, StableLocator,
                },
            },
            sync::treaty::{TurnLock, TurnMode::Fast, TurnWorkspace},
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};

use metal::model::ByteLength;

const PAGE: usize = 4096;
const CONFIG: Config = Config {
    granule: ByteLength::new(PAGE as u64),
    maximum: ByteLength::new(16 * PAGE as u64),
    regions: 3,
    grains: 16,
    roots: 8,
    allocations: 4,
    returns: 6,
    allowances: 2,
    edits: 128,
};

#[repr(align(4096))]
struct Page([MaybeUninit<u8>; PAGE]);

fn retain<R>(mut attempt: impl FnMut() -> Result<R, Error>) -> R {
    for _ in 0..16 {
        match attempt() {
            Ok(reference) => return reference,
            Err(Error::Busy) => {}
            Err(error) => panic!("unexpected retain error: {error:?}"),
        }
    }
    panic!("retain stayed Busy for 16 attempts");
}

// The Host fixture models one exact exclusive mapping of this Plot.
// Pair it using the same production constructor as the target consumers.
fn mapped<'a>(
    material: &mut Option<Plot>,
    bytes: &'a mut [MaybeUninit<u8>],
) -> Option<MappedStorage<'a>> {
    let allocation = material.take().unwrap();
    let mapping = unsafe { MappedRange::new(allocation.physical(), bytes) }.unwrap();
    Some(
        unsafe { MappedStorage::prepare(allocation, mapping) }
            .ok()
            .unwrap(),
    )
}

fn supplies() -> [Option<Plot>; 2] {
    supply().0
}

fn supply() -> ([Option<Plot>; 2], Allowance) {
    let mut blocks = [None, None];
    let mut allowance = None;
    bootstrap(|regions, mapping| {
        let base = regions.entries().next().unwrap().physical.start().get();
        let [first, second] = &mut blocks;
        let page = |index| range(base + index * PAGE as u64, base + (index + 1) * PAGE as u64);
        let mut initial = [Initial::new(page(0), first), Initial::new(page(1), second)];
        unsafe {
            regions.allocator(
                mapping,
                CONFIG,
                2 * PAGE as u64,
                &mut allowance,
                &mut initial,
            )
        }
        .unwrap()
        .unwrap();
    });
    (blocks, allowance.unwrap())
}

/// Actual shared supply used by Host domain fixtures. The returned owner
/// retains both upstream allocation receipts until explicitly settled.
pub(crate) struct FundedPendPool<P: 'static> {
    pub supply: &'static crate::basis::pend::PendPool<P>,
    pub records: &'static Pool<'static, Stable<crate::basis::pend::Pend<P>>>,
    pub(crate) edges: &'static Pool<'static, crate::basis::pend::EdgeMaterial>,
    record_group: crate::utils::allocator::treaty::pool::GroupId,
    edge_group: crate::utils::allocator::treaty::pool::GroupId,
    record_receipt: crate::utils::allocator::treaty::pool::GroupReceipt,
    edge_receipt: crate::utils::allocator::treaty::pool::GroupReceipt,
    allowance: Allowance,
    region: crate::utils::allocator::treaty::RegionId,
}

pub(crate) fn fund_pend_pool<P: Copy + Send + Sync + 'static>() -> FundedPendPool<P> {
    use crate::basis::pend::{EdgeMaterial, Pend, PendPool};
    use std::boxed::Box;

    let ([mut records, mut edges], allowance) = supply();
    let region = records.as_ref().unwrap().region();
    let record_directory = Box::leak(Box::new([GroupSlot::<Stable<Pend<P>>>::EMPTY]));
    let edge_directory = Box::leak(Box::new([GroupSlot::<EdgeMaterial>::EMPTY]));
    let record_page = Box::leak(Box::new(Page([MaybeUninit::uninit(); PAGE])));
    let edge_page = Box::leak(Box::new(Page([MaybeUninit::uninit(); PAGE])));
    let records_pool = &*Box::leak(Box::new(Pool::new(record_directory).unwrap()));
    let edges_pool = &*Box::leak(Box::new(Pool::new(edge_directory).unwrap()));
    let mut record_receipt = None;
    let mut edge_receipt = None;
    let record_group = unsafe {
        records_pool.install(
            &mut mapped(&mut records, &mut record_page.0),
            &mut record_receipt,
        )
    }
    .unwrap();
    let edge_group =
        unsafe { edges_pool.install(&mut mapped(&mut edges, &mut edge_page.0), &mut edge_receipt) }
            .unwrap();
    let supply = &*Box::leak(Box::new(PendPool::new(records_pool, edges_pool)));
    FundedPendPool {
        supply,
        records: records_pool,
        edges: edges_pool,
        record_group,
        edge_group,
        record_receipt: record_receipt.unwrap(),
        edge_receipt: edge_receipt.unwrap(),
        allowance,
        region,
    }
}

impl<P: Copy + Send + Sync> FundedPendPool<P> {
    /// Find the exact record in the original publisher's typed supply.
    pub(crate) fn root<T: Send + 'static>(
        &self,
        object: &crate::basis::cage::Published<T>,
        original: crate::basis::pend::PendId,
    ) -> crate::basis::pend::PooledRecord<P> {
        use crate::basis::pend::{RecordCursor, RecordDiscovery};
        let mut cursor = RecordCursor::default();
        for _ in 0..64 {
            match object.discover_root(self.supply, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) if record.pend_id() == original => return record,
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        panic!("original root in funded supply");
    }

    /// Find an independently stored derived record, never through a receiver.
    pub(crate) fn child(
        &self,
        original: crate::basis::pend::PendId,
    ) -> crate::basis::pend::PooledRecord<P> {
        use crate::basis::pend::{RecordCursor, RecordDiscovery};
        let mut cursor = RecordCursor::default();
        for _ in 0..64 {
            match self.supply.discover_child(&mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) if record.pend_id() == original => return record,
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        panic!("original child in funded supply");
    }
}

impl<P> FundedPendPool<P> {
    pub(crate) fn finish(self) {
        self.records.shut(self.record_group).unwrap();
        unsafe { self.records.begin_return(self.record_group, Fast) }.unwrap();
        self.records.finish_return(self.record_group, Fast).unwrap();
        self.record_receipt.acknowledge(self.records).unwrap();
        self.edges.shut(self.edge_group).unwrap();
        unsafe { self.edges.begin_return(self.edge_group, Fast) }.unwrap();
        self.edges.finish_return(self.edge_group, Fast).unwrap();
        self.edge_receipt.acknowledge(self.edges).unwrap();
        assert_eq!(self.allowance.balance().unwrap().occupied().get(), 0);
        self.allowance.shut(Some(self.region), Fast).unwrap();
        self.allowance.reclaim(Fast).ok().unwrap();
    }
}

/// The caller settles all records before returning the actual mapped groups.
pub(crate) fn with_pend_pool<P: Copy + Send + Sync + 'static, R>(
    run: impl FnOnce(
        &'static crate::basis::pend::PendPool<P>,
        &'static Pool<'static, Stable<crate::basis::pend::Pend<P>>>,
    ) -> R,
) -> R {
    let funding = fund_pend_pool();
    let result = run(funding.supply, funding.records);
    funding.finish();
    result
}

#[test]
fn installation_rejection_keeps_the_exact_allocation_and_mapping() {
    let [mut material, mut second] = supplies();
    let first_id = material.as_ref().unwrap().id();
    let second_id = second.as_ref().unwrap().id();
    let physical = material.as_ref().unwrap().physical();
    let second_physical = second.as_ref().unwrap().physical();
    let mut directory = [GroupSlot::<u64>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let mut extra = Page([MaybeUninit::uninit(); PAGE]);
    let bytes_address = bytes.0.as_mut_ptr().addr();
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt1 = None;
    assert_eq!(
        unsafe { pool.install(&mut None, &mut receipt1) },
        Err(Error::Material)
    );

    let short = range(physical.start().get(), physical.end().get() - 1);
    let mapping = unsafe { MappedRange::new(short, &mut bytes.0[..PAGE - 1]) }.unwrap();
    let (allocation, mut returned, reason) =
        unsafe { MappedStorage::prepare(material.take().unwrap(), mapping) }
            .err()
            .unwrap();
    assert_eq!(reason, crate::utils::allocator::treaty::Error::Range);
    assert_eq!(allocation.id(), first_id);
    assert_eq!(returned.physical(), short);
    assert_eq!(returned.bytes().as_mut_ptr().addr(), bytes_address);

    // Even an equally long, correctly aligned mapping of the other actual
    // Plot cannot be paired with the first. Both inputs survive.
    let mapping = unsafe { MappedRange::new(second_physical, &mut bytes.0) }.unwrap();
    let (allocation, mut returned, reason) = unsafe { MappedStorage::prepare(allocation, mapping) }
        .err()
        .unwrap();
    assert_eq!(reason, crate::utils::allocator::treaty::Error::Range);
    assert_eq!(allocation.id(), first_id);
    assert_eq!(returned.physical(), second_physical);
    assert_eq!(returned.bytes().as_mut_ptr().addr(), bytes_address);
    assert_eq!(pool.capacity().unwrap().groups, 0);

    material = Some(allocation);
    let mut paired = mapped(&mut material, &mut extra.0);
    let mut receipt2 = None;
    let first = unsafe { pool.install(&mut paired, &mut receipt2) }.unwrap();
    let supply = pool.supply(first).unwrap();
    assert_eq!(supply.allocation, first_id);
    assert_eq!(supply.geometry.slots, PAGE / supply.geometry.stride);
    assert!(supply.geometry.stride > size_of::<u64>());
    assert!(material.is_none() && paired.is_none());

    let mut paired = Some(
        unsafe { MappedStorage::prepare(second.take().unwrap(), returned) }
            .ok()
            .unwrap(),
    );
    let mut receipt3 = None;
    assert_eq!(
        unsafe { pool.install(&mut paired, &mut receipt3) },
        Err(Error::Directory)
    );
    let (allocation, mut mapping) = paired.take().unwrap().into_parts();
    assert_eq!(allocation.id(), second_id);
    assert_eq!(mapping.physical(), second_physical);
    assert_eq!(mapping.bytes().as_mut_ptr().addr(), bytes_address);
    assert_eq!(pool.capacity().unwrap().groups, 1);
}

#[test]
fn prepaid_position_rejects_material_from_another_construction_at_the_same_address() {
    let [mut material, _] = supplies();
    let physical = material.as_ref().unwrap().physical();
    let original = material.as_ref().unwrap().id();
    let mut directory = [GroupSlot::<u64>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::bounded(&mut directory, PAGE).unwrap();
    let mut growth = Some(std::boxed::Box::leak(std::boxed::Box::new(
        crate::utils::allocator::treaty::pool::Growth::new(physical),
    )));
    let (group, receiver) = pool.prepare(&mut growth).unwrap();
    let mut paired = mapped(&mut material, &mut bytes.0);
    let mut receipt = None;
    assert_eq!(
        unsafe { pool.install_prepared(group, &mut paired, &mut receipt) },
        Err(Error::Material)
    );
    assert_eq!(paired.as_ref().unwrap().id(), original);
    assert!(receipt.is_none());
    assert_eq!(pool.capacity().unwrap().slots, 0);
    receiver.shut().unwrap();
    pool.discard_empty(group).unwrap();
    let published = unsafe { pool.install(&mut paired, &mut receipt) }.unwrap();
    assert_ne!(published, group);
    assert_eq!(pool.supply(published).unwrap().allocation, original);
}

#[test]
fn the_layout_counts_alignment_state_and_zero_sized_values() {
    #[repr(align(128))]
    struct Overaligned;

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Overaligned>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut paired = mapped(&mut material, &mut bytes.0);
    let id = paired.as_ref().unwrap().id();
    let mut receipt4 = None;
    assert_eq!(
        unsafe { pool.install(&mut paired, &mut receipt4) },
        Err(Error::Layout)
    );
    assert_eq!(paired.as_ref().unwrap().id(), id);
    assert!(material.is_none());

    use crate::utils::allocator::treaty::pool::{VALUE_ALIGNMENT, VALUE_BYTES};
    #[repr(align(64))]
    struct Boundary([u8; VALUE_BYTES]);
    assert_eq!(size_of::<Boundary>(), VALUE_BYTES);
    assert_eq!(core::mem::align_of::<Boundary>(), VALUE_ALIGNMENT);
    assert_eq!(
        Geometry::of::<Boundary>(PAGE).unwrap().alignment,
        VALUE_ALIGNMENT
    );
    assert_eq!(
        Geometry::of::<[u8; VALUE_BYTES + 1]>(PAGE),
        Err(Error::Layout)
    );
    assert_eq!(
        Geometry::of::<[u8; 16 * PAGE]>(32 * PAGE),
        Err(Error::Layout)
    );
    assert_eq!(Boundary([0; VALUE_BYTES]).0[0], 0);

    let geometry = Geometry::of::<()>(PAGE).unwrap();
    assert!(geometry.stride > 0);
    assert_eq!(geometry.slots * geometry.stride + geometry.tail, PAGE);
    assert_eq!(Geometry::of::<()>(geometry.stride - 1), Err(Error::Layout));
}

#[test]
fn stable_lookup_coordinates_are_compact_and_checked_at_group_admission() {
    // The same compact position is used by typed and erased lookups, without
    // a separate tag for an absent key. The publication still has one word.
    assert_eq!(
        size_of::<StableKey<'static>>(),
        size_of::<(usize, u32, u32, usize)>()
    );
    assert_eq!(
        size_of::<Option<StableKey<'static>>>(),
        size_of::<StableKey<'static>>()
    );
    assert_eq!(
        size_of::<StableLocator<'static, 'static, u8>>(),
        size_of::<StableKey<'static>>()
    );
    assert_eq!(
        size_of::<Option<StableLocator<'static, 'static, u8>>>(),
        size_of::<StableKey<'static>>()
    );

    // Geometry is pure arithmetic: no large mapping or directory is needed
    // to check the last encodable slot and rejection of the next slot.
    if usize::BITS > 32 {
        let slots = usize::try_from(u64::from(u32::MAX) + 1).unwrap();
        let stride = Geometry::of::<()>(PAGE).unwrap().stride;
        let bytes = slots.checked_mul(stride).unwrap();
        assert_eq!(Geometry::of::<()>(bytes).unwrap().slots, slots);
        assert_eq!(Geometry::of::<()>(bytes + stride), Err(Error::Layout));
    }
}

#[test]
fn partial_groups_take_priority_and_destroyed_slots_wait_for_settlement() {
    struct Record<'a> {
        drops: &'a Cell<usize>,
        value: usize,
    }
    impl Drop for Record<'_> {
        fn drop(&mut self) {
            // A fresh Turn must be legal while the object's destructor runs.
            let own = TurnLock::new(());
            own.acquire(|_| ()).unwrap();
            self.drops.set(self.drops.get() + 1);
        }
    }

    let drops = Cell::new(0);
    let [mut first, mut second] = supplies();
    let mut directory = [const { GroupSlot::<Record<'_>>::EMPTY }; 2];
    let mut a = Page([MaybeUninit::uninit(); PAGE]);
    let mut b = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt5 = None;
    let first = unsafe { pool.install(&mut mapped(&mut first, a.0.as_mut_slice()), &mut receipt5) }
        .unwrap();
    let mut receipt6 = None;
    let second =
        unsafe { pool.install(&mut mapped(&mut second, b.0.as_mut_slice()), &mut receipt6) }
            .unwrap();
    let count = pool.supply(first).unwrap().geometry.slots;
    assert!(count >= 2);

    let mut reservation = None;
    let mut owner = None;
    pool.reserve(&mut reservation).unwrap();
    assert_eq!(pool.reserve(&mut reservation), Err(Error::Receiver));
    let prepared = reservation.take().unwrap().initialize(Record {
        drops: &drops,
        value: 1,
    });
    prepared.publish(&mut owner).ok().unwrap();
    let object = owner.take().unwrap();
    assert_eq!(object.get().value, 1);
    let address = ptr::from_ref(object.get()).addr();

    let mut claims = Vec::new();
    for _ in 1..count {
        pool.reserve(&mut reservation).unwrap();
        claims.push(reservation.take().unwrap());
    }
    assert_eq!(pool.supply(second).unwrap().free, 0);
    assert_eq!(pool.supply(first).unwrap().free, count);
    for _ in 0..count {
        pool.reserve(&mut reservation).unwrap();
        claims.push(reservation.take().unwrap());
    }
    assert_eq!(pool.reserve(&mut reservation), Err(Error::Full));

    let vacant = object.destroy().ok().unwrap();
    assert_eq!(drops.get(), 1);
    assert_eq!(pool.reserve(&mut reservation), Err(Error::Full));
    vacant.release().ok().unwrap();
    pool.reserve(&mut reservation).unwrap();
    let cancelled = reservation.take().unwrap().initialize(Record {
        drops: &drops,
        value: 2,
    });
    cancelled.publish(&mut owner).ok().unwrap();
    assert_eq!(ptr::from_ref(owner.as_ref().unwrap().get()).addr(), address);
    let object = owner.take().unwrap();

    let mut reservation = claims.pop().unwrap();
    reservation = reservation
        .initialize(Record {
            drops: &drops,
            value: 3,
        })
        .destroy()
        .ok()
        .unwrap();
    reservation.cancel().ok().unwrap();
    object.destroy().ok().unwrap().release().ok().unwrap();
    for claim in claims {
        claim.cancel().ok().unwrap();
    }
    assert_eq!(drops.get(), 3);
    assert_eq!(
        pool.capacity().unwrap(),
        Capacity {
            groups: 2,
            bytes: 2 * PAGE,
            slots: 2 * count,
            free: 2 * count
        }
    );
}

#[test]
fn simultaneous_claims_do_not_share_a_slot() {
    use std::{sync::Barrier, thread};

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<u64>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt7 = None;
    unsafe {
        pool.install(
            &mut mapped(&mut material, bytes.0.as_mut_slice()),
            &mut receipt7,
        )
    }
    .unwrap();
    let ready = Barrier::new(2);
    let pool = &pool;
    let addresses = thread::scope(|scope| {
        let claim = |value| {
            let ready = &ready;
            scope.spawn(move || {
                let mut reserved = None;
                pool.reserve(&mut reserved).unwrap();
                let mut held = None;
                reserved
                    .take()
                    .unwrap()
                    .initialize(value)
                    .publish(&mut held)
                    .ok()
                    .unwrap();
                let held = held.unwrap();
                let address = ptr::from_ref(held.get()).addr();
                ready.wait();
                assert_eq!(*held.get(), value);
                held.destroy().ok().unwrap().release().ok().unwrap();
                address
            })
        };
        let first = claim(11);
        let second = claim(23);
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_ne!(addresses[0], addresses[1]);
    let capacity = pool.capacity().unwrap();
    assert_eq!(capacity.free, capacity.slots);
}

#[test]
fn reserve_and_publish_commit_into_the_held_consumer_record() {
    use crate::utils::allocator::treaty::Error as SourceError;

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<u64>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt8 = None;
    unsafe {
        pool.install(
            &mut mapped(&mut material, bytes.0.as_mut_slice()),
            &mut receipt8,
        )
    }
    .unwrap();
    let free = pool.capacity().unwrap().free;
    let record = TurnLock::new((None, None));
    let mut work = TurnWorkspace::<2>::new();

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    plan.acquire(Fast, |held| {
        assert!(held.access_pair(&record, &record).is_none());
        assert_eq!(
            pool.reserve_held(held, &record, |record| &mut record.0),
            Err(Error::Source(SourceError::Protection))
        );
        assert!(held.access(&record).unwrap().0.is_none());
    })
    .unwrap();
    assert_eq!(pool.capacity().unwrap().free, free);

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    pool.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        pool.reserve_held(held, &record, |record| &mut record.0)
            .unwrap();
        assert_eq!(
            pool.reserve_held(held, &record, |record| &mut record.0),
            Err(Error::Receiver)
        );
    })
    .unwrap();
    assert_eq!(pool.capacity().unwrap().free, free - 1);

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    let reservation = plan
        .acquire(Fast, |held| held.access(&record).unwrap().0.take().unwrap())
        .unwrap();
    let prepared = reservation.initialize(17);

    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    let (prepared, error) = plan
        .acquire(Fast, |held| {
            prepared.publish_held(held, &record, |record| &mut record.1)
        })
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(error, Error::Source(SourceError::Protection));

    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    plan.insert(&record).unwrap();
    plan.acquire(Fast, |held| {
        assert!(held.access(&record).unwrap().1.is_none());
        prepared
            .publish_held(held, &record, |record| &mut record.1)
            .ok()
            .unwrap();
        assert_eq!(*held.access(&record).unwrap().1.as_ref().unwrap().get(), 17);
    })
    .unwrap();

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    let object = plan
        .acquire(Fast, |held| held.access(&record).unwrap().1.take().unwrap())
        .unwrap();
    object.destroy().ok().unwrap().release().ok().unwrap();
    assert_eq!(pool.capacity().unwrap().free, free);
}

#[test]
fn immediate_occupation_returns_unaccepted_values_and_charges_once() {
    use crate::utils::allocator::treaty::Error as SourceError;

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Cell<u64>>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let record = TurnLock::new(None);
    let mut work = TurnWorkspace::<2>::new();

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    plan.acquire(Fast, |held| {
        let (value, error) = pool
            .occupy_held(held, &record, |record| record, Cell::new(11))
            .err()
            .unwrap();
        assert_eq!(value.get(), 11);
        assert_eq!(error, Error::Source(SourceError::Protection));
        assert!(held.access(&record).unwrap().is_none());
    })
    .unwrap();

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    pool.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        let (value, error) = pool
            .occupy_held(held, &record, |record| record, Cell::new(13))
            .err()
            .unwrap();
        assert_eq!(value.get(), 13);
        assert_eq!(error, Error::Full);
        assert!(held.access(&record).unwrap().is_none());
    })
    .unwrap();

    let mut receipt = None;
    unsafe {
        pool.install(
            &mut mapped(&mut material, bytes.0.as_mut_slice()),
            &mut receipt,
        )
    }
    .unwrap();
    let free = pool.capacity().unwrap().free;
    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    pool.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        pool.occupy_held(held, &record, |record| record, Cell::new(17))
            .unwrap();
        let (value, error) = pool
            .occupy_held(held, &record, |record| record, Cell::new(19))
            .err()
            .unwrap();
        assert_eq!(value.get(), 19);
        assert_eq!(error, Error::Receiver);
        assert_eq!(
            held.access(&record).unwrap().as_ref().unwrap().get().get(),
            17
        );
    })
    .unwrap();
    assert_eq!(pool.capacity().unwrap().free, free - 1);

    let mut plan = work.plan();
    plan.insert(&record).unwrap();
    let original = plan
        .acquire(Fast, |held| held.access(&record).unwrap().take().unwrap())
        .unwrap();
    original.destroy().ok().unwrap().release().ok().unwrap();
    assert_eq!(pool.capacity().unwrap().free, free);
}

#[test]
fn all_unique_handles_transfer_a_send_value_between_workers() {
    use std::{sync::mpsc::sync_channel, thread};

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Cell<u64>>::EMPTY];
    let mut bytes = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt9 = None;
    unsafe {
        pool.install(
            &mut mapped(&mut material, bytes.0.as_mut_slice()),
            &mut receipt9,
        )
    }
    .unwrap();
    let pool = &pool;

    let (reserve, reserved) = sync_channel(1);
    let (prepare, prepared) = sync_channel(1);
    let (occupy, occupied) = sync_channel(1);
    let (settle, vacant) = sync_channel(1);
    thread::scope(|scope| {
        let first = scope.spawn(move || {
            let mut receipt = None;
            pool.reserve(&mut receipt).unwrap();
            reserve.send(receipt.unwrap()).ok().unwrap();
            let value: crate::utils::allocator::treaty::pool::Prepared<'_, '_, Cell<u64>> =
                prepared.recv().unwrap();
            let mut receiver = None;
            value.publish(&mut receiver).ok().unwrap();
            occupy.send(receiver.unwrap()).ok().unwrap();
            let destroyed: crate::utils::allocator::treaty::pool::DestructionReceipt<
                '_,
                '_,
                Cell<u64>,
            > = vacant.recv().unwrap();
            destroyed.release().ok().unwrap();
        });
        let second = scope.spawn(move || {
            let token: crate::utils::allocator::treaty::pool::Reservation<'_, '_, Cell<u64>> =
                reserved.recv().unwrap();
            prepare.send(token.initialize(Cell::new(71))).ok().unwrap();
            let object: crate::utils::allocator::treaty::pool::Occupied<'_, '_, Cell<u64>> =
                occupied.recv().unwrap();
            assert_eq!(object.get().get(), 71);
            object.get().set(73);
            assert_eq!(object.get().get(), 73);
            settle.send(object.destroy().ok().unwrap()).ok().unwrap();
        });
        first.join().unwrap();
        second.join().unwrap();
    });
    let capacity = pool.capacity().unwrap();
    assert_eq!(capacity.free, capacity.slots);
}

#[test]
fn stable_group_admission_checks_shared_supply_before_any_publication() {
    use crate::utils::allocator::treaty::Error as SourceError;

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<u64>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt = None;
    unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt) }.unwrap();
    let slots = pool.capacity().unwrap().free;
    assert!(slots > 1);
    let mut reservations = Vec::new();
    for _ in 0..slots - 1 {
        let mut reserved = None;
        pool.reserve(&mut reserved).unwrap();
        reservations.push(reserved.unwrap());
    }

    let receivers = TurnLock::new([const { None }; 2]);
    let initialized_key = Cell::new(None);
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    plan.insert(&receivers).unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(
            pool.check_slots_held(held, 1),
            Err(Error::Source(SourceError::Protection))
        );
        let (value, error) = pool
            .occupy_stable_held(
                held,
                &receivers,
                |slots| &mut slots[0],
                7,
                |_, _| panic!("rejected construction must not run"),
            )
            .err()
            .unwrap();
        assert_eq!((value, error), (7, Error::Source(SourceError::Protection)));
    })
    .unwrap();

    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    plan.insert(&receivers).unwrap();
    let (original, first) = plan
        .acquire(Fast, |held| {
            assert_eq!(pool.check_slots_held(held, 2), Err(Error::Full));
            assert_eq!(pool.check_publications_held(held, 2), Err(Error::Full));
            assert!(held.access(&receivers).unwrap().iter().all(Option::is_none));
            pool.check_publications_held(held, 1).unwrap();
            let first = pool
                .occupy_stable_held(
                    held,
                    &receivers,
                    |slots| &mut slots[0],
                    11,
                    |value, key| {
                        initialized_key.set(Some(key));
                        Stable::new(value)
                    },
                )
                .unwrap();
            let (value, error) = pool
                .occupy_stable_held(
                    held,
                    &receivers,
                    |slots| &mut slots[0],
                    13,
                    |_, _| panic!("occupied receiver must not construct"),
                )
                .err()
                .unwrap();
            assert_eq!((value, error), (13, Error::Receiver));
            let (value, error) = pool
                .occupy_stable_held(
                    held,
                    &receivers,
                    |slots| &mut slots[1],
                    17,
                    |_, _| panic!("exhausted pool must not construct"),
                )
                .err()
                .unwrap();
            assert_eq!((value, error), (17, Error::Full));
            assert!(held.access(&receivers).unwrap()[1].is_none());
            first
        })
        .unwrap();
    assert_eq!(pool.capacity().unwrap().free, 0);
    assert_eq!(*first.get(), 11);
    assert_eq!(initialized_key.get(), Some(original.key()));
    let detached = receivers
        .acquire(|slots| slots[0].take().unwrap().detach())
        .unwrap();
    assert_eq!(original.resolve().err(), Some(Error::Stale));
    let mut reclamation = None;
    let (detached, error) = detached.claim(&mut reclamation).err().unwrap();
    assert_eq!(error, Error::References);
    drop(first);
    detached.claim(&mut reclamation).ok().unwrap();
    reclamation
        .unwrap()
        .destroy()
        .ok()
        .unwrap()
        .release()
        .ok()
        .unwrap();
    for reservation in reservations {
        reservation.cancel().ok().unwrap();
    }
    assert_eq!(pool.capacity().unwrap().free, slots);
}

#[test]
fn stable_references_hold_the_detached_slot_until_an_exclusive_reclaim_settles() {
    use crate::utils::allocator::treaty::pool::Reclamation;
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::{sync::mpsc::sync_channel, thread};

    struct Record<'a>(&'a AtomicUsize, [u32; 4]);
    impl Drop for Record<'_> {
        fn drop(&mut self) {
            let lock = TurnLock::new(());
            lock.acquire(|_| self.0.fetch_add(1, Relaxed)).unwrap();
        }
    }

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<Record<'_>>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let drops = AtomicUsize::new(0);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt10 = None;
    let group =
        unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt10) }.unwrap();
    let slots = pool.capacity().unwrap().slots;
    let mut reserved = None;
    let mut occupied = None;
    pool.reserve(&mut reserved).unwrap();
    reserved
        .take()
        .unwrap()
        .initialize(Stable::new(Record(&drops, [11, 13, 17, 19])))
        .publish(&mut occupied)
        .ok()
        .unwrap();

    let original = TurnLock::new(occupied.take().map(|object| object.stabilize()));
    let mut lookup_work = TurnWorkspace::<2>::new();
    let mut plan = lookup_work.plan();
    plan.insert(&original).unwrap();
    let denied = plan
        .acquire(Fast, |held| {
            pool.publish_lookup_held(held, &original, Option::as_ref)
        })
        .unwrap();
    assert_eq!(
        denied.err(),
        Some(Error::Source(
            crate::utils::allocator::treaty::Error::Protection
        ))
    );
    let mut plan = lookup_work.plan();
    pool.plan(&mut plan).unwrap();
    plan.insert(&original).unwrap();
    let locator = plan
        .acquire(Fast, |held| {
            let locator = pool
                .publish_lookup_held(held, &original, Option::as_ref)
                .unwrap();
            assert!(
                locator
                    == pool
                        .publish_lookup_held(held, &original, Option::as_ref)
                        .unwrap()
            );
            locator
        })
        .unwrap();
    let key = locator.key();
    let found = retain(|| pool.resolve_key(key));
    assert_eq!(found.get().1, [11, 13, 17, 19]);
    drop(found);
    let reference = original
        .acquire(|original| {
            let owner = original.as_ref().unwrap();
            retain(|| owner.reference())
        })
        .unwrap();
    let address = ptr::from_ref(reference.get()).addr();
    let field_address = reference.get().1[1..].as_ptr().addr();
    let erased = retain(|| reference.try_retain())
        .project(|record| &record.1 as &(dyn core::any::Any + Send + Sync));
    assert!(erased.get().downcast_ref::<u64>().is_none());
    assert_eq!(erased.get().downcast_ref::<[u32; 4]>().unwrap()[0], 11);
    drop(erased);
    let failed = retain(|| reference.try_retain());
    assert!(std::panic::catch_unwind(|| failed.project::<[u32]>(|_| panic!("no view"))).is_err());
    let mut copies = Vec::new();
    for _ in 0..REFERENCE_LIMIT - 2 {
        copies.push(retain(|| reference.try_retain()));
    }
    assert_eq!(reference.try_retain().err(), Some(Error::References));
    assert_eq!(locator.resolve().err(), Some(Error::References));
    assert_eq!(pool.resolve_key(key).err(), Some(Error::References));
    let projection = reference.project(|record| &record.1[1..]);
    assert_eq!(projection.try_retain().err(), Some(Error::References));
    copies.clear();
    let detached = original
        .acquire(|original| original.take().unwrap().detach())
        .unwrap();
    assert_eq!(locator.resolve().err(), Some(Error::Stale));

    let recovery = TurnLock::new(None::<Reclamation<'_, '_, Record<'_>>>);
    let (release, wait) = sync_channel(0);
    thread::scope(|scope| {
        let old = scope.spawn(move || {
            // A holder can still retain while the base is detached.
            let old = retain(|| projection.try_retain());
            assert_eq!(old.get().as_ptr().addr(), field_address);
            assert_eq!(old.get(), &[13, 17, 19]);
            wait.recv().unwrap();
        });
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        pool.plan(&mut plan).unwrap();
        plan.insert(&recovery).unwrap();
        let result = plan
            .acquire(Fast, |held| {
                detached.claim_held(held, &recovery, |slot| slot)
            })
            .unwrap();
        release.send(()).unwrap();
        let (detached, error) = result.err().unwrap();
        assert_eq!(error, Error::References);
        old.join().unwrap();

        assert_eq!(drops.load(Relaxed), 0);
        assert_eq!(pool.capacity().unwrap().free, slots - 1);
        assert_eq!(pool.shut(group), Err(Error::Busy));
        let mut plan = work.plan();
        pool.plan(&mut plan).unwrap();
        plan.insert(&recovery).unwrap();
        plan.acquire(Fast, |held| {
            detached.claim_held(held, &recovery, |slot| slot)
        })
        .unwrap()
        .ok()
        .unwrap();
        let mut plan = work.plan();
        plan.insert(&recovery).unwrap();
        let reclaimed = plan
            .acquire(Fast, |held| held.access(&recovery).unwrap().take().unwrap())
            .unwrap();
        scope.spawn(move || {
            let _receipt = reclaimed.destroy().ok().unwrap();
        });
    });

    assert_eq!(drops.load(Relaxed), 1);
    assert_eq!(pool.shut(group), Err(Error::Busy));
    assert_eq!(pool.capacity().unwrap().free, slots - 1);
    // The destructor's worker exited without passing back a slot token.
    let mut cursor = ReleaseCursor::default();
    assert_eq!(
        pool.release_destroyed(&mut cursor, 0),
        Ok(ReleaseProgress::More)
    );
    assert_eq!(
        pool.release_destroyed(&mut cursor, 1),
        Ok(ReleaseProgress::Found(()))
    );
    pool.reserve(&mut reserved).unwrap();
    reserved
        .take()
        .unwrap()
        .initialize(Stable::new(Record(&drops, [11, 13, 17, 19])))
        .publish(&mut occupied)
        .ok()
        .unwrap();
    original
        .acquire(|original| *original = occupied.take().map(|object| object.stabilize()))
        .unwrap();
    let mut plan = lookup_work.plan();
    pool.plan(&mut plan).unwrap();
    plan.insert(&original).unwrap();
    let current = plan
        .acquire(Fast, |held| {
            pool.publish_lookup_held(held, &original, Option::as_ref)
        })
        .unwrap()
        .unwrap();
    assert!(current != locator);
    assert_ne!(current.key(), key);
    assert_eq!(locator.resolve().err(), Some(Error::Stale));
    assert_eq!(pool.resolve_key(key).err(), Some(Error::Stale));
    let reference = retain(|| pool.resolve_key(current.key()));
    assert_eq!(ptr::from_ref(reference.get()).addr(), address);
    drop(reference);
    let mut reclaim = None;
    let detached = original
        .acquire(|original| original.take().unwrap().detach())
        .unwrap();
    assert_eq!(current.resolve().err(), Some(Error::Stale));
    detached.claim(&mut reclaim).ok().unwrap();
    reclaim
        .unwrap()
        .destroy()
        .ok()
        .unwrap()
        .release()
        .ok()
        .unwrap();
    assert_eq!(drops.load(Relaxed), 2);
    assert_eq!(pool.capacity().unwrap().free, slots);
}

#[test]
fn erased_stable_key_cannot_resolve_through_another_typed_pool() {
    let [mut first, mut second] = supplies();
    let mut left_directory = [GroupSlot::<Stable<u32>>::EMPTY];
    let mut right_directory = [GroupSlot::<Stable<u64>>::EMPTY];
    let mut left_page = Page([MaybeUninit::uninit(); PAGE]);
    let mut right_page = Page([MaybeUninit::uninit(); PAGE]);
    let left = Pool::new(&mut left_directory).unwrap();
    let right = Pool::new(&mut right_directory).unwrap();
    let mut left_receipt = None;
    let mut right_receipt = None;
    unsafe { left.install(&mut mapped(&mut first, &mut left_page.0), &mut left_receipt) }.unwrap();
    unsafe {
        right.install(
            &mut mapped(&mut second, &mut right_page.0),
            &mut right_receipt,
        )
    }
    .unwrap();

    let left_owner = TurnLock::new(None);
    let right_owner = TurnLock::new(None);
    let mut work = TurnWorkspace::<4>::new();
    let mut plan = work.plan();
    left.plan(&mut plan).unwrap();
    right.plan(&mut plan).unwrap();
    plan.insert(&left_owner).unwrap();
    plan.insert(&right_owner).unwrap();
    let (left_key, right_key) = plan
        .acquire(Fast, |held| {
            let (left_locator, left_ref) = left
                .occupy_stable_held(
                    held,
                    &left_owner,
                    |slot| slot,
                    7,
                    |value, _| Stable::new(value),
                )
                .unwrap();
            let (right_locator, right_ref) = right
                .occupy_stable_held(
                    held,
                    &right_owner,
                    |slot| slot,
                    11,
                    |value, _| Stable::new(value),
                )
                .unwrap();
            assert_eq!(*left_ref.get(), 7);
            assert_eq!(*right_ref.get(), 11);
            (left_locator.key(), right_locator.key())
        })
        .unwrap();

    assert_ne!(left_key, right_key);
    assert_eq!(left.resolve_key(right_key).err(), Some(Error::Stale));
    assert_eq!(right.resolve_key(left_key).err(), Some(Error::Stale));
    assert_eq!(*retain(|| left.resolve_key(left_key)).get(), 7);
    assert_eq!(*retain(|| right.resolve_key(right_key)).get(), 11);

    let left_detached = left_owner
        .acquire(|slot| slot.take().unwrap().detach())
        .unwrap();
    let right_detached = right_owner
        .acquire(|slot| slot.take().unwrap().detach())
        .unwrap();
    let mut left_reclaim = None;
    let mut right_reclaim = None;
    left_detached.claim(&mut left_reclaim).ok().unwrap();
    right_detached.claim(&mut right_reclaim).ok().unwrap();
    left_reclaim
        .unwrap()
        .destroy()
        .ok()
        .unwrap()
        .release()
        .ok()
        .unwrap();
    right_reclaim
        .unwrap()
        .destroy()
        .ok()
        .unwrap()
        .release()
        .ok()
        .unwrap();
    assert_eq!(left.resolve_key(left_key).err(), Some(Error::Stale));
    assert_eq!(right.resolve_key(right_key).err(), Some(Error::Stale));
}

#[test]
fn reserved_turn_contribution_survives_ordinary_reference_saturation() {
    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<TurnLock<u32>>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt = None;
    unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt) }.unwrap();
    let free = pool.capacity().unwrap().free;

    let owner = TurnLock::new(None);
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    plan.insert(&owner).unwrap();
    let (locator, original) = plan
        .acquire(Fast, |held| {
            pool.occupy_stable_held(
                held,
                &owner,
                |slot| slot,
                7,
                |value, _| Stable::with_turn(TurnLock::new(value)),
            )
            .ok()
            .unwrap()
        })
        .unwrap();
    let key = locator.key();
    let mut ordinary = Vec::new();
    for _ in 0..REFERENCE_LIMIT - 3 {
        ordinary.push(retain(|| original.try_retain()));
    }
    assert_eq!(original.try_retain().err(), Some(Error::References));
    assert_eq!(pool.resolve_key(key).err(), Some(Error::References));

    // A weak plan must return Busy while the real directory remains held
    // by a peer. Release the peer even if a regressed lookup queues instead.
    std::thread::scope(|scope| {
        use std::{sync::mpsc::sync_channel, time::Duration};

        let pool = &pool;
        let (entered, ready) = sync_channel(0);
        let (release, leave) = sync_channel(0);
        let holder = scope.spawn(move || {
            let mut work = TurnWorkspace::<1>::new();
            let mut plan = work.plan();
            pool.plan(&mut plan).unwrap();
            plan.acquire(Fast, |_| {
                entered.send(()).unwrap();
                leave.recv().unwrap();
            })
            .unwrap();
        });
        ready.recv().unwrap();
        let (report, observed) = sync_channel(1);
        let lookup = scope.spawn(move || {
            let mut work = TurnWorkspace::<1>::new();
            let mut pins = [const { None }; 1];
            let mut plan = work.plan_with_pins(&mut pins);
            let result = pool.plan_key(key, &mut plan, |state| (state, state));
            drop(plan);
            assert!(pins[0].is_none());
            report.send(result).unwrap();
        });
        let result = observed.recv_timeout(Duration::from_secs(5));
        release.send(()).unwrap();
        holder.join().unwrap();
        lookup.join().unwrap();
        assert_eq!(result, Ok(Err(Error::Busy)));
    });

    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    // An existing contribution in this plan is not reacquired.
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    let mut competing = TurnWorkspace::<1>::new();
    let mut competing_pins = [const { None }; 1];
    let mut contender = competing.plan_with_pins(&mut competing_pins);
    assert_eq!(
        pool.plan_key(key, &mut contender, |state| (state, state)),
        Err(Error::Busy)
    );
    drop(contender);
    assert_eq!(original.try_retain().err(), Some(Error::References));

    // Abandoning a partial plan also returns the reserved contribution.
    drop(plan);
    assert!(pins[0].is_none());
    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    let detached = owner.acquire(|slot| slot.take().unwrap().detach()).unwrap();
    assert_eq!(pool.resolve_key(key).err(), Some(Error::Stale));
    drop(original);
    ordinary.clear();
    let mut reclaim = None;
    let (detached, error) = detached.claim(&mut reclaim).err().unwrap();
    assert_eq!(error, Error::References);
    plan.acquire(Fast, |held| {
        let (state, _) = held
            .access_pinned(|view| {
                let lock = view.downcast_ref::<TurnLock<u32>>()?;
                Some((lock, lock))
            })
            .unwrap();
        assert_eq!(*state, 7);
        *state = 11;
    })
    .unwrap();
    assert!(pins[0].is_none());
    detached.claim(&mut reclaim).ok().unwrap();
    reclaim
        .unwrap()
        .destroy()
        .ok()
        .unwrap()
        .release()
        .ok()
        .unwrap();
    assert_eq!(pool.capacity().unwrap().free, free);
    let mut plan = work.plan_with_pins(&mut pins);
    assert_eq!(
        pool.plan_key(key, &mut plan, |state| (state, state)),
        Err(Error::Stale)
    );
}

#[test]
fn managed_stable_base_keeps_detached_publication_until_pin_ends() {
    use crate::utils::allocator::treaty::{
        Error as SourceError,
        pool::{SlotCursor, StablePhase},
    };
    use crate::utils::index::Discovery;

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<TurnLock<u32>>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt = None;
    let group =
        unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt) }.unwrap();
    let free = pool.capacity().unwrap().free;
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    let locator = plan
        .acquire(Fast, |held| {
            pool.occupy_managed_held(held, 7, |value, _| TurnLock::new(value))
                .ok()
                .unwrap()
        })
        .unwrap();
    let key = locator.key();
    let reference = retain(|| locator.resolve());
    let mut cursor = SlotCursor::default();
    assert!(matches!(
        pool.discover_managed(&mut cursor, 0, |_, _| true),
        Ok(Discovery::More)
    ));
    assert!(matches!(
        pool.discover_managed(&mut cursor, 1, |_, _| true),
        Ok(Discovery::Found(found)) if found == key
    ));
    assert!(matches!(
        pool.discover_managed(&mut cursor, 1, |_, _| true),
        Ok(Discovery::More)
    ));
    let mut ended = false;
    for _ in 0..=free {
        match pool.discover_managed(&mut cursor, 1, |_, _| true).unwrap() {
            Discovery::More => {}
            Discovery::End => {
                ended = true;
                break;
            }
            Discovery::Found(_) => panic!("the pass must not repeat its candidate"),
        }
    }
    assert!(ended);
    assert_eq!(pool.capacity().unwrap().free, free - 1);
    assert_eq!(
        pool.inspect_managed(key, |_, phase| phase),
        Ok(StablePhase::Published)
    );

    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(
            pool.detach_managed_held(held, key),
            Err(Error::Source(SourceError::Protection))
        );
        assert_eq!(
            pool.take_managed_held(held, key).err(),
            Some(Error::Receiver)
        );
    })
    .unwrap();

    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan(&mut plan).unwrap();
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(pool.detach_managed_held(held, key), Err(Error::References));
    })
    .unwrap();
    drop(reference);

    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan(&mut plan).unwrap();
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    plan.acquire(Fast, |held| {
        pool.detach_managed_held(held, key).unwrap();
        assert_eq!(
            pool.retain_planned(held, |_| true).err(),
            Some(Error::Stale)
        );
        assert_eq!(
            pool.take_managed_held(held, key).err(),
            Some(Error::References)
        );
        let (state, _) = held
            .access_pinned(|view| {
                let lock = view.downcast_ref::<TurnLock<u32>>()?;
                Some((lock, lock))
            })
            .unwrap();
        assert_eq!(*state, 7);
        *state = 11;
    })
    .unwrap();
    assert_eq!(
        pool.inspect_managed(key, |_, phase| phase),
        Ok(StablePhase::Detached)
    );
    assert_eq!(pool.resolve_key(key).err(), Some(Error::Stale));
    assert!(matches!(
        pool.discover_managed(&mut cursor, 64, |_, phase| phase == StablePhase::Detached),
        Ok(Discovery::Found(found)) if found == key
    ));
    assert_eq!(pool.shut(group), Err(Error::Busy));
    assert_eq!(pool.capacity().unwrap().free, free - 1);

    let original = pool.take_managed(key).unwrap();
    assert_eq!(original.acquire(|value| *value), Ok(11));
    assert_eq!(pool.capacity().unwrap().free, free);
    assert_eq!(
        pool.inspect_managed(key, |_, phase| phase),
        Err(Error::Stale)
    );

    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    let next = plan
        .acquire(Fast, |held| {
            pool.occupy_managed_held(held, 13, |value, _| TurnLock::new(value))
                .ok()
                .unwrap()
        })
        .unwrap();
    assert_ne!(next.key(), key);
    assert_eq!(pool.resolve_key(key).err(), Some(Error::Stale));

    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan(&mut plan).unwrap();
    pool.plan_key(next.key(), &mut plan, |state| (state, state))
        .unwrap();
    plan.acquire(Fast, |held| pool.detach_managed_held(held, next.key()))
        .unwrap()
        .unwrap();
    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    let _original = plan
        .acquire(Fast, |held| pool.take_managed_held(held, next.key()))
        .unwrap()
        .unwrap();
    assert_eq!(pool.capacity().unwrap().free, free);
    pool.shut(group).unwrap();
    unsafe { pool.begin_return(group, Fast) }.unwrap();
    pool.finish_return(group, Fast).unwrap();
    receipt.unwrap().acknowledge(&pool).unwrap();
}

#[test]
fn managed_detachment_requires_the_exact_pin_and_all_ordinary_borrows_returned() {
    use crate::utils::allocator::treaty::{Error as SourceError, pool::StablePhase};

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<TurnLock<u32>>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt = None;
    let group =
        unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt) }.unwrap();
    let free = pool.capacity().unwrap().free;
    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    let (first, second) = plan
        .acquire(Fast, |held| {
            (
                pool.occupy_managed_held(held, 7, |value, _| TurnLock::new(value))
                    .ok()
                    .unwrap(),
                pool.occupy_managed_held(held, 13, |value, _| TurnLock::new(value))
                    .ok()
                    .unwrap(),
            )
        })
        .unwrap();
    let key = first.key();
    let reference = retain(|| first.resolve()).project(|state| state);
    let other = retain(|| second.resolve()).project(|state| state);
    let extra = reference.try_retain().unwrap();
    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan(&mut plan).unwrap();
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(
            pool.detach_managed_held(held, second.key()),
            Err(Error::Source(SourceError::Protection))
        );
        assert_eq!(pool.detach_managed_held(held, key), Err(Error::References));
    })
    .unwrap();
    assert_eq!(
        pool.inspect_managed(key, |_, phase| phase),
        Ok(StablePhase::Published)
    );
    drop(extra);

    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan(&mut plan).unwrap();
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(pool.detach_managed_held(held, key), Err(Error::References));
        drop(reference);
        pool.detach_managed_held(held, key).unwrap();
        assert_eq!(
            pool.take_managed_held(held, key).err(),
            Some(Error::References)
        );
    })
    .unwrap();
    assert_eq!(
        pool.inspect_managed(key, |_, phase| phase),
        Ok(StablePhase::Detached)
    );
    assert_eq!(pool.resolve_key(key).err(), Some(Error::Stale));
    assert_eq!(*pool.take_managed(key).unwrap().get_mut(), 7);

    let key = second.key();
    let mut plan = work.plan_with_pins(&mut pins);
    pool.plan(&mut plan).unwrap();
    pool.plan_key(key, &mut plan, |state| (state, state))
        .unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(pool.detach_managed_held(held, key), Err(Error::References));
        drop(other);
        pool.detach_managed_held(held, key).unwrap();
    })
    .unwrap();
    assert_eq!(*pool.take_managed(key).unwrap().get_mut(), 13);
    assert_eq!(pool.capacity().unwrap().free, free);
    pool.shut(group).unwrap();
    unsafe { pool.begin_return(group, Fast) }.unwrap();
    pool.finish_return(group, Fast).unwrap();
    receipt.unwrap().acknowledge(&pool).unwrap();
}

#[test]
fn planned_turn_keeps_its_original_stable_lock_live_after_detachment() {
    struct Record {
        state: TurnLock<u32>,
        authority: u32,
    }

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<Record>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt = None;
    unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt) }.unwrap();
    let free = pool.capacity().unwrap().free;

    let owner = TurnLock::new(None);
    let mut publication = TurnWorkspace::<2>::new();
    let mut plan = publication.plan();
    pool.plan(&mut plan).unwrap();
    plan.insert(&owner).unwrap();
    let (locator, first) = plan
        .acquire(Fast, |held| {
            pool.occupy_stable_held(
                held,
                &owner,
                |slot| slot,
                (),
                |(), _| {
                    Stable::new(Record {
                        state: TurnLock::new(7),
                        authority: 11,
                    })
                },
            )
            .ok()
            .unwrap()
        })
        .unwrap();
    let reference = retain(|| locator.resolve());
    assert_eq!(reference.get().authority, 11);
    drop(first);
    let pinned = reference.project(|record| record);

    // Fill ordinary reference capacity before planning settlement. An existing
    // counted projection must not need another retain to protect its Turn.
    let mut others = Vec::new();
    for _ in 0..REFERENCE_LIMIT - 2 {
        others.push(retain(|| pinned.try_retain()));
    }
    assert_eq!(pinned.try_retain().err(), Some(Error::References));

    let peer = TurnLock::new(13);
    assert_eq!(size_of::<TurnWorkspace<2>>(), 2 * size_of::<usize>());
    {
        let mut work = TurnWorkspace::<2>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert_pinned(pinned.into_turn(|record| &record.state))
            .unwrap();
        plan.insert(&peer).unwrap();

        // The original owner can close discovery while the plan exists.
        // Neither the projection nor a planned lock borrows that owner.
        let detached = owner.acquire(|slot| slot.take().unwrap().detach()).unwrap();
        assert_eq!(locator.resolve().err(), Some(Error::Stale));
        let mut reclaim = None;
        let (detached, error) = detached.claim(&mut reclaim).err().unwrap();
        assert_eq!(error, Error::References);
        assert!(reclaim.is_none());

        plan.acquire(Fast, |held| {
            let (state, authority) = held
                .access_pinned(|view| {
                    let record = view.downcast_ref::<Record>()?;
                    Some((&record.state, &record.authority))
                })
                .unwrap();
            assert_eq!((*state, *authority), (7, 11));
            *state = 17;
            *held.access(&peer).unwrap() = 19;
        })
        .unwrap();
        assert!(pins[0].is_none());
        assert_eq!(others[0].get().state.acquire(|state| *state), Ok(17));
        assert_eq!(peer.acquire(|state| *state), Ok(19));
        // Exactly one contribution was returned by the plan, not by the
        // weak locator. An abandoned plan must return its contribution too.
        let extra = retain(|| others[0].try_retain());
        assert_eq!(extra.try_retain().err(), Some(Error::References));
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert_pinned(extra.into_turn(|record| &record.state))
            .unwrap();
        let (detached, error) = detached.claim(&mut reclaim).err().unwrap();
        assert_eq!(error, Error::References);
        drop(plan);
        assert!(pins[0].is_none());
        others.clear();

        detached.claim(&mut reclaim).ok().unwrap();
        reclaim
            .unwrap()
            .destroy()
            .ok()
            .unwrap()
            .release()
            .ok()
            .unwrap();
    }
    assert_eq!(pool.capacity().unwrap().free, free);
    assert_eq!(locator.resolve().err(), Some(Error::Stale));
}

#[test]
fn ordinary_value_moves_out_without_running_its_destructor_in_the_turn() {
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    struct Record<'a>(&'a AtomicUsize);
    impl Drop for Record<'_> {
        fn drop(&mut self) {
            TurnLock::new(())
                .acquire(|_| self.0.fetch_add(1, Relaxed))
                .unwrap();
        }
    }

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Record<'_>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let drops = AtomicUsize::new(0);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt = None;
    unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt) }.unwrap();
    let free = pool.capacity().unwrap().free;
    let mut reserved = None;
    let mut occupied = None;
    pool.reserve(&mut reserved).unwrap();
    reserved
        .take()
        .unwrap()
        .initialize(Record(&drops))
        .publish(&mut occupied)
        .ok()
        .unwrap();

    let original = occupied.take().unwrap();
    let peer = TurnLock::new(());
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    plan.insert(&peer).unwrap();
    let (original, error) = plan
        .acquire(Fast, |held| original.take_held(held))
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(
        error,
        Error::Source(crate::utils::allocator::treaty::Error::Protection)
    );
    assert_eq!(pool.capacity().unwrap().free, free - 1);
    assert_eq!(drops.load(Relaxed), 0);

    let mut plan = work.plan();
    pool.plan(&mut plan).unwrap();
    let original = plan
        .acquire(Fast, |held| original.take_held(held))
        .unwrap()
        .ok()
        .unwrap();
    assert_eq!(pool.capacity().unwrap().free, free);
    assert_eq!(drops.load(Relaxed), 0);
    drop(original);
    assert_eq!(drops.load(Relaxed), 1);
}

#[test]
fn recovery_releases_an_ordinary_object_after_its_destroyer_exits() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    struct Record<'a>(&'a AtomicUsize);

    impl Drop for Record<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Relaxed);
        }
    }

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Record<'_>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let drops = AtomicUsize::new(0);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt11 = None;
    let group =
        unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt11) }.unwrap();
    let slots = pool.capacity().unwrap().slots;
    let mut reserved = None;
    let mut occupied = None;
    pool.reserve(&mut reserved).unwrap();
    reserved
        .unwrap()
        .initialize(Record(&drops))
        .publish(&mut occupied)
        .ok()
        .unwrap();
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let _receipt = occupied.unwrap().destroy().ok().unwrap();
            })
            .join()
            .unwrap();
    });

    assert_eq!(pool.shut(group), Err(Error::Busy));
    assert_eq!(pool.capacity().unwrap().free, slots - 1);
    assert_eq!(
        pool.release_destroyed(&mut ReleaseCursor::default(), 1),
        Ok(ReleaseProgress::Found(()))
    );
    assert_eq!(pool.capacity().unwrap().free, slots);
    assert_eq!(drops.load(Relaxed), 1);
}

#[test]
fn a_direct_completion_beyond_the_scan_budget_cannot_release_a_later_object() {
    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Stable<u64>>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt12 = None;
    let group =
        unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt12) }.unwrap();
    let slots = pool.capacity().unwrap().slots;
    assert!(slots > 64);
    let mut prefix = [const { None }; 64];
    for place in &mut prefix {
        pool.reserve(place).unwrap();
    }
    let destroy = || {
        let mut reserved = None;
        let mut occupied = None;
        let mut reclamation = None;
        pool.reserve(&mut reserved).unwrap();
        reserved
            .unwrap()
            .initialize(Stable::new(37))
            .publish(&mut occupied)
            .ok()
            .unwrap();
        let owner = occupied.unwrap().stabilize();
        let reference = retain(|| owner.reference());
        let address = ptr::from_ref(reference.get()).addr();
        drop(reference);
        owner.detach().claim(&mut reclamation).ok().unwrap();
        (address, reclamation.unwrap().destroy().ok().unwrap())
    };
    let (address, direct) = destroy();
    assert_eq!(
        pool.release_destroyed(&mut ReleaseCursor::default(), 64),
        Ok(ReleaseProgress::More)
    );
    assert_eq!(pool.capacity().unwrap().free, slots - 65);
    direct.release().ok().unwrap();
    assert_eq!(pool.capacity().unwrap().free, slots - 64);

    let (original, old) = destroy();
    assert_eq!(original, address);
    let mut cursor = ReleaseCursor::default();
    assert_eq!(
        pool.release_destroyed(&mut cursor, usize::MAX),
        Ok(ReleaseProgress::More)
    );
    assert_eq!(cursor.position(), 64);
    let mut earlier = cursor;
    assert_eq!(
        pool.release_destroyed(&mut cursor, 0),
        Ok(ReleaseProgress::More)
    );
    assert_eq!(cursor, earlier);
    assert_eq!(
        pool.release_destroyed(&mut cursor, 1),
        Ok(ReleaseProgress::Found(()))
    );
    // A copied scan position confers no second release of the same slot.
    assert_eq!(
        pool.release_destroyed(&mut earlier, 1),
        Ok(ReleaseProgress::More)
    );
    assert_eq!(cursor, earlier);
    assert_eq!(pool.capacity().unwrap().free, slots - 64);
    let (reused, current) = destroy();
    assert_eq!(reused, address);
    let (old, error) = old.release().err().unwrap();
    assert_eq!(error, Error::Stale);
    assert_eq!(pool.capacity().unwrap().free, slots - 65);
    current.release().ok().unwrap();
    for place in prefix {
        place.unwrap().cancel().ok().unwrap();
    }
    pool.shut(group).unwrap();
    assert_eq!(old.release().err().unwrap().1, Error::Stale);
}

#[test]
fn a_destructor_with_unknown_outcome_does_not_make_the_slot_reusable() {
    struct Fault;

    impl Drop for Fault {
        fn drop(&mut self) {
            panic!("destructor fault");
        }
    }

    let [mut material, _] = supplies();
    let mut directory = [GroupSlot::<Fault>::EMPTY];
    let mut page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut receipt13 = None;
    let group =
        unsafe { pool.install(&mut mapped(&mut material, &mut page.0), &mut receipt13) }.unwrap();
    let slots = pool.capacity().unwrap().slots;
    let mut reserved = None;
    let mut occupied = None;
    pool.reserve(&mut reserved).unwrap();
    reserved
        .unwrap()
        .initialize(Fault)
        .publish(&mut occupied)
        .ok()
        .unwrap();
    assert!(std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let _receipt = occupied.unwrap().destroy().ok().unwrap();
            })
            .join()
            .is_err()
    }));

    let mut cursor = ReleaseCursor::default();
    for _ in 0..slots {
        assert_eq!(
            pool.release_destroyed(&mut cursor, 1),
            Ok(ReleaseProgress::More)
        );
    }
    assert_eq!(
        pool.release_destroyed(&mut cursor, 2),
        Ok(ReleaseProgress::End)
    );
    assert_eq!(pool.capacity().unwrap().free, slots - 1);
    assert_eq!(pool.shut(group), Err(Error::Busy));
}

#[test]
fn a_shut_group_keeps_its_original_charge_and_receipt_through_refund() {
    use crate::utils::allocator::treaty::{Error as SourceError, Pending};

    let ([mut a, mut b], allowance) = supply();
    let region = a.as_ref().unwrap().region();
    let source = allowance.source();
    let mut directory = [const { GroupSlot::<u64>::EMPTY }; 2];
    let mut left = Page([MaybeUninit::uninit(); PAGE]);
    let mut right = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let (original, b) = {
        let mut receipt14 = None;
        let a = unsafe { pool.install(&mut mapped(&mut a, &mut left.0), &mut receipt14) }.unwrap();
        let mut receipt15 = None;
        let b = unsafe { pool.install(&mut mapped(&mut b, &mut right.0), &mut receipt15) }.unwrap();
        let original = pool.supply(a).unwrap();
        let pool = &pool;
        std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    let physical = pool.shut(a).unwrap();
                    assert_eq!(pool.shut(a), Ok(physical));
                    assert_eq!(pool.supply(a), Err(Error::Stale));
                    assert_eq!(pool.finish_return(a, Fast), Err(Error::Busy));
                })
                .join()
                .unwrap();
        });
        (original, b)
    };
    let mut reserved = None;
    pool.reserve(&mut reserved).unwrap();
    assert_eq!(pool.shut(b), Err(Error::Busy));
    assert_eq!(pool.capacity().unwrap().groups, 1);
    assert_eq!(pool.capacity().unwrap().bytes, 2 * PAGE);
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        2 * PAGE as u64
    );
    assert_eq!(source.pending(region, &mut 0, 64), Ok(Pending::End));

    let physical = {
        let Retirement::Shutting(a, physical) = pool.retirement(&mut 0, 1).unwrap() else {
            panic!("expected the original shut group from the Pool root");
        };
        // The fixture is the sole mapping owner and no slot from A escaped.
        unsafe { pool.begin_return(a, Fast) }.unwrap();
        physical
    };
    assert_eq!(
        source.pending(region, &mut 0, 64),
        Ok(Pending::Found(original.retirement))
    );
    let done = source.finish_return(original.retirement, Fast).unwrap();
    assert_eq!(source.finish_return(original.retirement, Fast), Ok(done));
    assert_eq!(done.physical, physical);
    assert_eq!(done.allocation, original.allocation);
    assert_eq!(pool.capacity().unwrap().bytes, 2 * PAGE);
    assert_eq!(allowance.balance().unwrap().occupied().get(), PAGE as u64);
    let Retirement::Returning(a) = pool.retirement(&mut 0, 1).unwrap() else {
        panic!("expected the handed-off group from the Pool root");
    };
    let (left, right) = std::thread::scope(|scope| {
        let left =
            scope.spawn(|| pool.finish_return(a, crate::utils::sync::treaty::TurnMode::Slow));
        let right =
            scope.spawn(|| pool.finish_return(a, crate::utils::sync::treaty::TurnMode::Slow));
        (left.join().unwrap(), right.join().unwrap())
    });
    assert_eq!(left, Ok(done));
    assert_eq!(right, Ok(done));
    assert_eq!(pool.finish_return(a, Fast), Ok(done));
    assert_eq!(
        source.finish_return(original.retirement, Fast),
        Err(SourceError::Stale)
    );
    assert_eq!(pool.capacity().unwrap().bytes, PAGE);
    let mut cursor = 0;
    assert_eq!(pool.retirement(&mut cursor, 1), Ok(Retirement::More));
    assert_eq!(pool.retirement(&mut cursor, 1), Ok(Retirement::End));
    assert_eq!(cursor, 0);

    reserved.take().unwrap().cancel().ok().unwrap();
    pool.shut(b).unwrap();
    assert_eq!(pool.reserve(&mut reserved), Err(Error::Full));
    unsafe { pool.begin_return(b, Fast) }.unwrap();
    pool.finish_return(b, Fast).unwrap();
    assert_eq!(
        pool.capacity().unwrap(),
        Capacity {
            groups: 0,
            bytes: 0,
            slots: 0,
            free: 0
        }
    );
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
}

#[test]
fn an_id_from_another_pool_cannot_close_a_same_index_group() {
    let [mut a, mut b] = supplies();
    let mut left = [GroupSlot::<u64>::EMPTY];
    let mut right = [GroupSlot::<u64>::EMPTY];
    let mut old = Page([MaybeUninit::uninit(); PAGE]);
    let mut new = Page([MaybeUninit::uninit(); PAGE]);
    let first = Pool::new(&mut left).unwrap();
    let second = Pool::new(&mut right).unwrap();
    let mut receipt16 = None;
    let original =
        unsafe { first.install(&mut mapped(&mut a, &mut old.0), &mut receipt16) }.unwrap();
    let mut receipt17 = None;
    unsafe { second.install(&mut mapped(&mut b, &mut new.0), &mut receipt17) }.unwrap();
    assert_eq!(second.shut(original), Err(Error::Stale));
    assert_eq!(second.capacity().unwrap().groups, 1);
}

#[test]
fn retired_group_history_is_independent_of_runtime_directory_reuse() {
    let ([mut first, mut second], allowance) = supply();
    let mut directory = [GroupSlot::<Stable<u64>>::EMPTY];
    let mut first_page = Page([MaybeUninit::uninit(); PAGE]);
    let mut next_page = Page([MaybeUninit::uninit(); PAGE]);
    let pool = Pool::new(&mut directory).unwrap();
    let mut first_receipt = None;
    let mut next_receipt = None;
    let mut first = mapped(&mut first, &mut first_page.0);
    let original = unsafe { pool.install(&mut first, &mut first_receipt) }.unwrap();
    let owner = TurnLock::new(None);
    let publish = |value| {
        let mut reserved = None;
        pool.reserve(&mut reserved).unwrap();
        let mut occupied = None;
        reserved
            .unwrap()
            .initialize(Stable::new(value))
            .publish(&mut occupied)
            .ok()
            .unwrap();
        owner
            .acquire(|owner| *owner = occupied.map(|object| object.stabilize()))
            .unwrap();
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        pool.plan(&mut plan).unwrap();
        plan.insert(&owner).unwrap();
        plan.acquire(Fast, |held| {
            pool.publish_lookup_held(held, &owner, Option::as_ref)
        })
        .unwrap()
        .unwrap()
    };
    let retire = || {
        let detached = owner
            .acquire(|owner| owner.take().unwrap().detach())
            .unwrap();
        let mut reclaim = None;
        detached.claim(&mut reclaim).ok().unwrap();
        reclaim
            .unwrap()
            .destroy()
            .ok()
            .unwrap()
            .release()
            .ok()
            .unwrap();
    };
    let old = publish(11);
    assert_eq!(*retain(|| old.resolve()).get(), 11);
    retire();
    let first_receipt = first_receipt.unwrap();
    assert_eq!(first_receipt.id(), original);
    assert_eq!(first_receipt.acknowledge(&pool), Err(Error::Busy));
    let mut next = mapped(&mut second, &mut next_page.0);
    pool.shut(original).unwrap();
    assert_eq!(old.resolve().err(), Some(Error::Stale));
    unsafe { pool.begin_return(original, Fast) }.unwrap();
    let returned = pool.finish_return(original, Fast).unwrap();
    assert_eq!(pool.finish_return(original, Fast), Ok(returned));
    assert_eq!(
        unsafe { pool.install(&mut next, &mut next_receipt) },
        Err(Error::Directory)
    );
    assert!(next.is_some() && next_receipt.is_none());
    first_receipt.acknowledge(&pool).unwrap();
    assert_eq!(old.resolve().err(), Some(Error::Stale));
    assert_eq!(pool.finish_return(original, Fast), Err(Error::Stale));
    let successor = unsafe { pool.install(&mut next, &mut next_receipt) }.unwrap();
    assert_ne!(original, successor);
    assert_eq!(first_receipt.acknowledge(&pool), Err(Error::Stale));
    assert_eq!(pool.shut(original), Err(Error::Stale));
    assert_eq!(pool.capacity().unwrap().groups, 1);
    let current = publish(23);
    assert!(old != current);
    assert_eq!(old.resolve().err(), Some(Error::Stale));
    assert_eq!(*retain(|| current.resolve()).get(), 23);
    assert_eq!(pool.shut(successor), Err(Error::Busy));
    retire();
    assert_eq!(current.resolve().err(), Some(Error::Stale));
    pool.shut(successor).unwrap();
    unsafe { pool.begin_return(successor, Fast) }.unwrap();
    pool.finish_return(successor, Fast).unwrap();
    next_receipt.unwrap().acknowledge(&pool).unwrap();
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
}

#[test]
fn cage_child_and_use_edges_charge_the_same_actual_supply() {
    use crate::basis::{
        cage::{CageId, CageStorage, Error as CageError, ObjectProgress, ObjectSlot},
        pend::{
            self, HoldingSlot, PreparedUse, RecordCursor, RecordDiscovery, RetirementProgress,
            RootSupply, SweepProgress, UseTarget,
        },
    };
    use crate::utils::identity::treaty::Generation;
    use std::boxed::Box;

    crate::utils::sync::local::supply::<7>();
    let funding = fund_pend_pool::<CageId>();
    let supply = funding.supply;
    let pool = funding.edges;
    let capacity = pool.capacity().unwrap().free;
    assert!(capacity > 1);
    let mut reservations = Vec::new();
    for _ in 0..capacity - 1 {
        let mut reserved = None;
        pool.reserve(&mut reserved).unwrap();
        reservations.push(reserved.unwrap());
    }

    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object = Box::leak(Box::new(ObjectSlot::new()));
    let subject = home
        .directory()
        .publish_cage(Box::leak(Box::new(CageStorage::new())), object, Fast)
        .unwrap();
    let cage = subject.reference().unwrap();
    let left = Box::leak(Box::new(HoldingSlot::new()));
    let right = Box::leak(Box::new(HoldingSlot::new()));
    let child = Box::leak(Box::new(HoldingSlot::new()));
    let other = Box::leak(Box::new(HoldingSlot::new()));
    let (first, first_revoker) = subject
        .issue_bind(RootSupply::new(supply, left), Fast)
        .unwrap();
    let (second, revoker) = subject
        .issue_bind(RootSupply::new(supply, right), Fast)
        .unwrap();
    let root = |original| {
        let mut cursor = RecordCursor::default();
        for _ in 0..64 {
            match subject.discover_root(supply, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) if record.pend_id() == original => return record,
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        panic!("original Cage root must remain discoverable");
    };
    assert_eq!(pool.capacity().unwrap().free, 1);

    let (derived, _) = cage.derive_bind(first, supply, child, Fast).unwrap();
    assert_eq!(pool.capacity().unwrap().free, 0);
    assert!(matches!(
        cage.derive_bind(second, supply, other, Fast),
        Err(CageError::Pend(pend::Error::Pool(Error::Full)))
    ));
    let original = derived.pend_id();
    derived.release().unwrap();
    assert_eq!(
        supply.advance_child_reclamation(&mut RecordCursor::default(), 64, Fast),
        Ok(RetirementProgress::Found(original))
    );
    assert_eq!(pool.capacity().unwrap().free, 1);

    // Distinct authorization branches have separate ordinal spaces, but
    // their simultaneous Use preparations must count the shared last slot.
    let target = UseTarget::new::<u64>(
        ptr::from_ref(object).addr(),
        Generation::FIRST,
        0usize,
        Generation::FIRST,
    );
    let mut work = TurnWorkspace::<6>::new();
    let mut pins = [const { None }; 4];
    let mut plan = work.plan_with_pins(&mut pins);
    first.plan(&mut plan).unwrap();
    second.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        let left = first.prepare_use(held, target).unwrap();
        let right = second.prepare_use(held, target).unwrap();
        assert_eq!(
            PreparedUse::check_group(held, [&left, &right].into_iter()),
            Err(pend::Error::Pool(Error::Full))
        );
        assert!(matches!(
            first.prepare_use_after(held, target, core::iter::once(&left)),
            Err(pend::Error::Pool(Error::Full))
        ));
    })
    .unwrap();
    assert_eq!(pool.capacity().unwrap().free, 1);

    let mut plan = work.plan_with_pins(&mut pins);
    first.plan(&mut plan).unwrap();
    let accepted = plan
        .acquire(Fast, |held| {
            Ok::<_, pend::Error>(first.prepare_use(held, target)?.publish(held))
        })
        .unwrap()
        .unwrap();
    let registration = accepted.locator();
    assert_eq!(pool.capacity().unwrap().free, 0);
    assert!(matches!(
        cage.derive_bind(second, supply, other, Fast),
        Err(CageError::Pend(pend::Error::Pool(Error::Full)))
    ));
    let sweep = first_revoker.revoke().unwrap();
    let mut discovered = None;
    for _ in 0..4 {
        if let pend::Discovery::Use(candidate) = sweep.discover(Fast).unwrap() {
            discovered = Some(candidate);
            break;
        }
    }
    let candidate = discovered.expect("original sustained use");
    assert!(candidate == registration);
    let mut plan = work.plan_with_pins(&mut pins);
    registration.plan_retirement(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(registration.check_handoff(held), Ok(true));
        registration.acknowledge_handoff(held);
        assert_eq!(registration.check_handoff(held), Ok(false));
        accepted.release(held);
        assert_eq!(
            registration.check_retirement(held),
            Err(pend::Error::Receiver)
        );
    })
    .unwrap();

    assert_eq!(pool.capacity().unwrap().free, 1);
    assert_eq!(sweep.advance(Fast), Ok(SweepProgress::Settled));

    let (derived, _) = cage.derive_bind(second, supply, other, Fast).unwrap();
    assert_eq!(pool.capacity().unwrap().free, 0);
    let sweep = revoker.revoke().unwrap();
    let mut settled = false;
    for _ in 0..8 {
        if sweep.advance(Fast).unwrap() == SweepProgress::Settled {
            settled = true;
            break;
        }
    }
    assert!(settled);
    // Sweep returns the edge independently of the child's old holding.
    assert_eq!(pool.capacity().unwrap().free, 1);
    let second_record = root(second.pend_id());
    second.release().unwrap();
    assert_eq!(second_record.reclaim(Fast), Err(pend::Error::References));
    derived.release().unwrap();
    assert_eq!(
        supply.advance_child_reclamation(&mut RecordCursor::default(), 64, Fast),
        Ok(RetirementProgress::Found(derived.pend_id()))
    );
    assert_eq!(pool.capacity().unwrap().free, 1);

    first.release().unwrap();
    root(first.pend_id()).reclaim(Fast).unwrap();
    second_record.reclaim(Fast).unwrap();
    subject.revoke(Fast).unwrap();
    assert!(matches!(
        subject.advance(Fast),
        Ok(ObjectProgress::Detached)
    ));
    let returned = object.returned().unwrap().unwrap();
    let _owner = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    for reservation in reservations {
        reservation.cancel().ok().unwrap();
    }
    assert_eq!(pool.capacity().unwrap().free, capacity);
    funding.finish();
}

#[test]
fn compact_pend_and_relationship_material_have_independent_real_supply() {
    use crate::basis::{
        cage::{CageId, CageStorage, Error as CageError, ObjectProgress, ObjectSlot},
        material::CellPermit,
        pend::{
            self, EdgeMaterial, HoldingSlot, Pend, PendPool, RecordCursor, RecordDiscovery,
            RootSupply,
        },
    };
    use std::boxed::Box;

    // Cage, Root, parent holding, parent Node, child, and both pools.
    // The default five-node Host fixture cannot admit this operation.
    crate::utils::sync::local::supply::<7>();

    // The largest currently measured authority must be admissible as a
    // complete stable record, rather than a detached permission payload.
    assert!(Geometry::of::<Stable<Pend<CellPermit>>>(PAGE).is_ok());

    let ([mut records, mut edges], _) = supply();
    let record_directory = Box::leak(Box::new([GroupSlot::<Stable<Pend<CageId>>>::EMPTY]));
    let edge_directory = Box::leak(Box::new([GroupSlot::<EdgeMaterial>::EMPTY]));
    let record_page = Box::leak(Box::new(Page([MaybeUninit::uninit(); PAGE])));
    let edge_page = Box::leak(Box::new(Page([MaybeUninit::uninit(); PAGE])));
    let records_pool = &*Box::leak(Box::new(Pool::new(record_directory).unwrap()));
    let edges_pool = &*Box::leak(Box::new(Pool::new(edge_directory).unwrap()));
    let mut record_receipt = None;
    let mut edge_receipt = None;
    let record_group = unsafe {
        records_pool.install(
            &mut mapped(&mut records, &mut record_page.0),
            &mut record_receipt,
        )
    }
    .unwrap();
    let edge_group =
        unsafe { edges_pool.install(&mut mapped(&mut edges, &mut edge_page.0), &mut edge_receipt) }
            .unwrap();
    let record_capacity = records_pool.capacity().unwrap().free;
    let edge_capacity = edges_pool.capacity().unwrap().free;
    assert!(record_capacity > 1 && edge_capacity > 0);

    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object = Box::leak(Box::new(ObjectSlot::new()));
    let published = home
        .directory()
        .publish_cage(Box::leak(Box::new(CageStorage::new())), object, Fast)
        .unwrap();
    let cage = published.reference().unwrap();
    let supply = &*Box::leak(Box::new(PendPool::new(records_pool, edges_pool)));
    let root = &*Box::leak(Box::new(HoldingSlot::new()));
    let child = Box::leak(Box::new(HoldingSlot::new()));
    let (first, stale) = published
        .issue_bind(RootSupply::new(supply, root), Fast)
        .unwrap();
    assert_eq!(records_pool.capacity().unwrap().free, record_capacity - 1);
    assert_eq!(edges_pool.capacity().unwrap().free, edge_capacity);

    let mut reserved = Vec::new();
    for _ in 1..record_capacity {
        let mut claim = None;
        records_pool.reserve(&mut claim).unwrap();
        reserved.push(claim.unwrap());
    }
    assert_eq!(
        cage.derive_bind(first, supply, child, Fast).err(),
        Some(CageError::Pend(pend::Error::Pool(Error::Full)))
    );
    assert_eq!(edges_pool.capacity().unwrap().free, edge_capacity);
    reserved.pop().unwrap().cancel().ok().unwrap();
    let (second, _) = cage.derive_bind(first, supply, child, Fast).unwrap();
    assert_eq!(records_pool.capacity().unwrap().free, 0);
    assert_eq!(edges_pool.capacity().unwrap().free, edge_capacity - 1);
    // The actual typed supplier has distinct root and child discovery.
    // The receiving positions own neither record.
    assert_ne!(first.pend_id(), second.pend_id());
    let mut roots = RecordCursor::default();
    let RecordDiscovery::Found(first_record) =
        published.discover_root(supply, &mut roots, 64).unwrap()
    else {
        panic!("the origin retains the original root");
    };
    assert_eq!(first_record.pend_id(), first.pend_id());
    assert!(matches!(
        published.discover_root(supply, &mut roots, 64),
        Ok(RecordDiscovery::End)
    ));
    let mut children = RecordCursor::default();
    let RecordDiscovery::Found(second_record) = supply.discover_child(&mut children, 64).unwrap()
    else {
        panic!("the supply retains the original child");
    };
    assert_eq!(second_record.pend_id(), second.pend_id());
    assert!(matches!(
        supply.discover_child(&mut children, 64),
        Ok(RecordDiscovery::End)
    ));

    // A counted common view can observe the actual Node even when the
    // original Pool has no ordinary object capacity left.
    first
        .with_borrow(Fast, |borrow| {
            assert_eq!(
                borrow.observe(),
                Ok(pend::RecordObservation {
                    holdings: 1,
                    revoked: false,
                })
            );
            first.release().unwrap();
            assert_eq!(
                borrow.observe(),
                Ok(pend::RecordObservation {
                    holdings: 0,
                    revoked: false,
                })
            );
            assert_eq!(first_record.reclaim(Fast), Err(pend::Error::References));
        })
        .unwrap();
    assert_eq!(first_record.reclaim(Fast), Err(pend::Error::References));
    second.release().unwrap();
    let mut cursor = pend::RecordCursor::default();
    let pend::RecordDiscovery::Found(discovered) = supply.discover_child(&mut cursor, 64).unwrap()
    else {
        panic!("the pool retains the original child");
    };
    assert_eq!(discovered.pend_id(), second.pend_id());
    assert_eq!(
        supply.advance_child_reclamation(&mut pend::RecordCursor::default(), 64, Fast),
        Ok(pend::RetirementProgress::Found(second.pend_id()))
    );
    assert_eq!(discovered.reclaim(Fast), Err(pend::Error::Receiver));
    assert_eq!(edges_pool.capacity().unwrap().free, edge_capacity);
    assert_eq!(records_pool.capacity().unwrap().free, 1);
    // The old discovery is no longer a valid return appointment.
    assert_eq!(second_record.reclaim(Fast), Err(pend::Error::Receiver));
    assert_eq!(records_pool.capacity().unwrap().free, 1);
    first_record.reclaim(Fast).unwrap();
    for reservation in reserved {
        reservation.cancel().ok().unwrap();
    }
    assert_eq!(records_pool.capacity().unwrap().free, record_capacity);

    let (next, revoker) = published
        .issue_bind(RootSupply::new(supply, root), Fast)
        .unwrap();
    assert_ne!(first.pend_id(), next.pend_id());
    assert_eq!(stale.revoke().err(), Some(pend::Error::Receiver));

    // The independent receiving position must not be needed for weak
    // discovery and revocation of this branch.
    std::thread::scope(|scope| {
        use std::{sync::mpsc::sync_channel, time::Duration};

        let (entered, ready) = sync_channel(0);
        let (release, leave) = sync_channel(0);
        let holder = scope.spawn(move || {
            let mut work = TurnWorkspace::<1>::new();
            let mut plan = work.plan();
            root.plan(&mut plan);
            plan.acquire(Fast, |_| {
                entered.send(()).unwrap();
                leave.recv().unwrap();
            })
            .unwrap();
        });
        ready.recv().unwrap();
        let (report, observed) = sync_channel(1);
        let lookup = scope.spawn(move || {
            report.send(revoker.revoke()).unwrap();
        });
        let result = observed.recv_timeout(Duration::from_secs(5));
        release.send(()).unwrap();
        holder.join().unwrap();
        lookup.join().unwrap();
        assert_eq!(result.unwrap().unwrap().pend_id(), next.pend_id());
    });
    next.release().unwrap();
    let RecordDiscovery::Found(record) = published
        .discover_root(supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("the new root remains discoverable");
    };
    assert_eq!(record.pend_id(), next.pend_id());
    record.reclaim(Fast).unwrap();
    assert_eq!(records_pool.capacity().unwrap().free, record_capacity);
    // A receive position need not supply or retain a root record. It can
    // receive another grant while the old exhausted root still exists.
    let receiver = &*Box::leak(Box::new(HoldingSlot::new()));
    let (first_root, first_revoker) = published
        .issue_bind(RootSupply::new(supply, receiver), Fast)
        .unwrap();
    assert!(matches!(
        published.issue_bind(RootSupply::new(supply, receiver), Fast),
        Err(CageError::Pend(pend::Error::Installed))
    ));
    assert_eq!(records_pool.capacity().unwrap().free, record_capacity - 1);
    first_root.release().unwrap();
    let (second_root, second_revoker) = published
        .issue_bind(RootSupply::new(supply, receiver), Fast)
        .unwrap();
    assert_ne!(first_root.pend_id(), second_root.pend_id());
    assert_eq!(first_root.release(), Err(pend::Error::Receiver));
    assert_eq!(records_pool.capacity().unwrap().free, record_capacity - 2);
    let mut cursor = pend::RecordCursor::default();
    let pend::RecordDiscovery::Found(root_record) =
        published.discover_root(supply, &mut cursor, 64).unwrap()
    else {
        panic!("the origin retains its pooled roots");
    };
    assert!(
        root_record.pend_id() == first_root.pend_id()
            || root_record.pend_id() == second_root.pend_id()
    );
    let other_object = Box::leak(Box::new(ObjectSlot::new()));
    let other = home
        .directory()
        .publish_cage(Box::leak(Box::new(CageStorage::new())), other_object, Fast)
        .unwrap();
    assert!(matches!(
        other.discover_root(supply, &mut pend::RecordCursor::default(), 64),
        Ok(pend::RecordDiscovery::End)
    ));
    other.revoke(Fast).unwrap();
    assert_eq!(other.advance(Fast), Ok(ObjectProgress::Detached));
    let other_return = other_object.returned().unwrap().unwrap();
    other_return.take().unwrap();
    other_return.retire(Fast).unwrap();
    second_root.release().unwrap();
    drop(first_revoker);
    drop(second_revoker);

    published.revoke(Fast).unwrap();
    let mut detached = false;
    for _ in 0..32 {
        match published.advance(Fast).unwrap() {
            ObjectProgress::Pending => {}
            ObjectProgress::Detached => {
                detached = true;
                break;
            }
            ObjectProgress::AwaitUse(_) => panic!("these roots have no uses"),
        }
    }
    assert!(detached);
    let returned = object.returned().unwrap().unwrap();
    returned.take().unwrap();
    assert_eq!(
        returned.retire(Fast),
        Err(CageError::Pend(pend::Error::References))
    );
    let mut cursor = pend::RecordCursor::default();
    let mut roots = 0;
    for _ in 0..64 {
        match returned.discover_root(supply, &mut cursor, 64).unwrap() {
            pend::RecordDiscovery::Found(record) => {
                assert!(record.resume_revocation().unwrap().is_some());
                record.reclaim(Fast).unwrap();
                roots += 1;
            }
            pend::RecordDiscovery::More => {}
            pend::RecordDiscovery::End => break,
        }
    }
    assert_eq!(roots, 2);
    assert_eq!(root_record.reclaim(Fast), Err(pend::Error::Receiver));
    returned.retire(Fast).unwrap();
    assert_eq!(records_pool.capacity().unwrap().free, record_capacity);
    assert_eq!(
        supply.advance_detached_reclamation(&mut pend::RecordCursor::default(), 64),
        Ok(pend::RetirementProgress::End)
    );

    records_pool.shut(record_group).unwrap();
    unsafe { records_pool.begin_return(record_group, Fast) }.unwrap();
    records_pool.finish_return(record_group, Fast).unwrap();
    record_receipt.unwrap().acknowledge(records_pool).unwrap();
    edges_pool.shut(edge_group).unwrap();
    unsafe { edges_pool.begin_return(edge_group, Fast) }.unwrap();
    edges_pool.finish_return(edge_group, Fast).unwrap();
    edge_receipt.unwrap().acknowledge(edges_pool).unwrap();
}

/// Fund a real Cage Segment pool, then retire its original mapped groups.
/// This fixture owns the upstream allocation and group receipts throughout.
pub(crate) fn with_cage_segment_pool<R>(
    run: impl FnOnce(&'static Pool<'static, crate::basis::cage::Segment>) -> R,
) -> R {
    use crate::basis::cage::Segment;
    use std::boxed::Box;

    let ([mut first, mut second], allowance) = supply();
    let region = first.as_ref().unwrap().region();
    let directory = Box::leak(Box::new([const { GroupSlot::<Segment>::EMPTY }; 2]));
    let pool = &*Box::leak(Box::new(Pool::new(directory).unwrap()));
    let first_page = Box::leak(Box::new(Page([MaybeUninit::uninit(); PAGE])));
    let second_page = Box::leak(Box::new(Page([MaybeUninit::uninit(); PAGE])));
    let mut first_receipt = None;
    let mut second_receipt = None;
    let first = unsafe {
        pool.install(
            &mut mapped(&mut first, &mut first_page.0),
            &mut first_receipt,
        )
    }
    .unwrap();
    let second = unsafe {
        pool.install(
            &mut mapped(&mut second, &mut second_page.0),
            &mut second_receipt,
        )
    }
    .unwrap();

    let result = run(pool);
    for (group, receipt) in [
        (first, first_receipt.unwrap()),
        (second, second_receipt.unwrap()),
    ] {
        pool.shut(group).unwrap();
        unsafe { pool.begin_return(group, Fast) }.unwrap();
        pool.finish_return(group, Fast).unwrap();
        receipt.acknowledge(pool).unwrap();
    }
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
    allowance.shut(Some(region), Fast).unwrap();
    allowance.reclaim(Fast).ok().unwrap();
    result
}
