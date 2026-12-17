//! A typed record group backed by a real disjoint native metadata allocation.
use super::*;

type Records<P> = Pool<'static, Stable<Pend<P>>>;

pub(super) struct Storage<P: 'static> {
    groups: [GroupSlot<'static, Stable<Pend<P>>>; 1],
    records: MaybeUninit<Records<P>>,
    pend: MaybeUninit<PendPool<P>>,
}

impl<P: Copy + Send + Sync> Storage<P> {
    pub(super) const fn new() -> Self {
        Self {
            groups: [GroupSlot::EMPTY],
            records: MaybeUninit::uninit(),
            pend: MaybeUninit::uninit(),
        }
    }

    /// The guest exclusively supplies two checked Bare RAM pages: allocator
    /// backing and the actual typed record group. Edges use the original shared pool.
    #[inline(never)]
    pub(super) unsafe fn install(
        &'static mut self,
        boot: &Boot<'_>,
        base: u64,
        edges: &'static EdgePool,
    ) -> Funding<P> {
        let mut material = None;
        let mut budget = None;
        let mut receipt = None;
        let (records, group, source) = unsafe {
            pool_material::install_at(
                boot,
                base,
                &mut self.groups,
                &mut material,
                &mut budget,
                &mut receipt,
            )
        };
        let records = self.records.write(records);
        let pend = self.pend.write(PendPool::new(records, edges));
        Funding {
            records,
            group,
            source,
            budget: budget.unwrap(),
            receipt: receipt.unwrap(),
            pend,
            base,
        }
    }
}

pub(super) struct Funding<P: 'static> {
    pub(super) records: &'static Records<P>,
    group: GroupId,
    source: &'static Allocator,
    budget: Allowance,
    receipt: GroupReceipt,
    pub(super) pend: &'static PendPool<P>,
    base: u64,
}

impl<P> Funding<P> {
    pub(super) fn refund(self) {
        refund_pool(
            self.records,
            self.group,
            self.source,
            &self.budget,
            &self.receipt,
            self.base,
        );
    }
}
