//! Native ordinary Flat record supply, retained through the owned root.
use super::*;

type Records = Pool<'static, Stable<Pend<FlatPermit>>>;

/// The fixture retains the original allocation, not just a record directory.
pub(super) struct Supply {
    records: &'static Records,
    group: GroupId,
    source: &'static Allocator,
    budget: Allowance,
    receipt: GroupReceipt,
    pub(super) pend: &'static PendPool<FlatPermit>,
}

impl Supply {
    #[inline(never)]
    pub(super) fn install(boot: &Boot<'_>, edges: &'static EdgePool) -> Self {
        static mut GROUPS: [GroupSlot<'static, Stable<Pend<FlatPermit>>>; 1] = [GroupSlot::EMPTY];
        static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
        static mut PEND: MaybeUninit<PendPool<FlatPermit>> = MaybeUninit::uninit();

        let mut material = None;
        let mut budget = None;
        let mut receipt = None;
        // The disjoint Flat fixture is funded before installing any translation.
        let (records, group, source) = unsafe {
            pool_material::install_at(
                boot,
                FLAT_PEND_BASE,
                &mut *(&raw mut GROUPS),
                &mut material,
                &mut budget,
                &mut receipt,
            )
        };
        let records = unsafe { (&mut *(&raw mut RECORDS)).write(records) };
        let pend = unsafe { (&mut *(&raw mut PEND)).write(PendPool::new(records, edges)) };
        Self {
            records,
            group,
            source,
            budget: budget.unwrap(),
            receipt: receipt.unwrap(),
            pend,
        }
    }

    pub(super) fn refund(self) {
        refund_pool(
            self.records,
            self.group,
            self.source,
            &self.budget,
            &self.receipt,
            FLAT_PEND_BASE,
        );
    }
}
