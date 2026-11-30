use limen_server::{
    entry::boot::Boot,
    metal::memory::allocator::treaty::{
        Allocation, Allocator, Allowance, Config, Initial, MappedStorage,
        pool::{GroupId, GroupReceipt, GroupSlot, Pool},
    },
};

use super::memory::{extent, mapped, retirement};

use limen_treaty::model::{ByteLength, PhysicalRange};

pub(super) const PAGE: usize = 4096;
pub(super) fn group_extent_at(base: u64) -> PhysicalRange {
    extent(base + PAGE as u64, base + 2 * PAGE as u64)
}

const CONFIG: Config = Config {
    granule: ByteLength::new(PAGE as u64),
    maximum: ByteLength::new(PAGE as u64),
    regions: 1,
    grains: 1,
    roots: 1,
    allocations: 1,
    returns: 2,
    allowances: 1,
    edits: 2,
};

/// Call once during the guest's exclusive boot for each disjoint extent.
pub(super) unsafe fn install_at<T>(
    boot: &Boot<'_>,
    base: u64,
    directory: &'static mut [GroupSlot<'static, T>],
    allocation: &mut Option<Allocation>,
    allowance: &mut Option<Allowance>,
    receipt: &mut Option<GroupReceipt>,
) -> (Pool<'static, T>, GroupId, &'static Allocator) {
    let root = extent(base, base + PAGE as u64);
    let group_extent = group_extent_at(base);
    let scope = extent(base, group_extent.end().get());
    let evidence = retirement(boot, scope);
    let mut scratch = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE as u64), Some(&evidence), &mut scratch)
        .unwrap();
    // Bare RV64 has a canonical identity mapping for these disjoint, checked
    // RAM pages. Neither has an alias or a prior owner in this fixture.
    let mut backing = Some(unsafe { mapped(root) });
    let source = unsafe {
        regions.allocator(
            &mut backing,
            CONFIG,
            PAGE as u64,
            allowance,
            &mut [Initial::new(group_extent, allocation)],
        )
    }
    .unwrap()
    .unwrap();
    let pool = Pool::new(directory).unwrap();
    let mapping = unsafe { mapped(group_extent) };
    let mut paired = Some(
        unsafe { MappedStorage::prepare(allocation.take().unwrap(), mapping) }
            .ok()
            .unwrap(),
    );
    let group = unsafe { pool.install(&mut paired, receipt) }.unwrap();

    assert!(allocation.is_none() && paired.is_none());
    (pool, group, source)
}
