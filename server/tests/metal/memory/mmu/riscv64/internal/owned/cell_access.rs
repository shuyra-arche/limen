//! Exercise the actual Cell authority record and edge supply under the owned root.
use super::*;
use limen_server::basis::{
    cage::{ObjectProgress, ObjectSlot},
    cell::{
        AccessPreparation, AccessRequest, AccessStorage, CellObject, CellPermit, CellReturn,
        Rights, derive_pooled_access, direct::ByteRequest,
    },
};
use limen_treaty::model::ByteOffset;

#[path = "../../../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

type Records = Pool<'static, Stable<Pend<CellPermit>>>;

/// The fixture retains the original allocation, not just a record directory.
pub(super) struct Supply {
    records: &'static Records,
    group: GroupId,
    source: &'static Allocator,
    budget: Allowance,
    receipt: GroupReceipt,
    pub(super) pend: &'static PendPool<CellPermit>,
}

impl Supply {
    #[inline(never)]
    pub(super) fn install(boot: &Boot<'_>, edges: &'static EdgePool) -> Self {
        static mut GROUPS: [GroupSlot<'static, Stable<Pend<CellPermit>>>; 1] = [GroupSlot::EMPTY];
        static mut RECORDS: MaybeUninit<Records> = MaybeUninit::uninit();
        static mut PEND: MaybeUninit<PendPool<CellPermit>> = MaybeUninit::uninit();

        let mut material = None;
        let mut budget = None;
        let mut receipt = None;
        // The disjoint Cell fixture is funded before installing any translation.
        let (records, group, source) = unsafe {
            pool_material::install_at(
                boot,
                CELL_PEND_BASE,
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

    #[inline(never)]
    pub(super) fn check(&self, tree: &Tree<'_>, edges: &EdgePool) {
        static HOME: CageStorage = CageStorage::new();
        static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
        static RETURN: CellReturn = CellReturn::new();
        static SPEND: InitialSpend = InitialSpend::for_cells();
        static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
        static OWNER: ByteRequest = ByteRequest::new();
        static PREPARATION: AccessPreparation = AccessPreparation::new();
        static mut ACCESS: AccessStorage<1> = AccessStorage::new();
        static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
        static ROOT: HoldingSlot<CellPermit> = HoldingSlot::new();
        static CHILD: HoldingSlot<CellPermit> = HoldingSlot::new();

        assert!(Context::current().is_some_and(|context| context != Context::BARE));
        let before = tree.allowance.balance().unwrap();
        let records = self.records.capacity().unwrap().free;
        let edge_count = edges.capacity().unwrap().free;
        assert!(records >= 2 && edge_count >= 1);

        let slot = unsafe {
            (&mut *(&raw mut SLOT)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESS)).unwrap())
        };
        let end = BASE + PAGES as u64 * PAGE;
        // The installed working root retains the identity relationship to this
        // free ordinary page. The original Bare-only byte effect is not used.
        let (material, spending, closing) = unsafe {
            allocation::allocate(
                tree.allowance,
                extent(end - PAGE, end),
                mapped,
                &SPEND,
                &ALLOCATION,
            )
        };
        let allocation = material.id();
        let private = slot.create_private(spending, material, Fast).ok().unwrap();
        let cell = private.id();
        closing.revoke().unwrap();
        spending.release().unwrap();
        let home = HOME.create().unwrap();
        let object = private
            .publish_in(home.directory(), &OBJECT, &RETURN, Fast)
            .ok()
            .unwrap();

        let full = ByteOffset::new(0).range(ByteLength::new(PAGE)).unwrap();
        let byte = ByteOffset::new(11).range(ByteLength::new(1)).unwrap();
        let request = AccessRequest::for_direct_bytes(&OWNER, Rights::READ);
        let (parent, revoke) = object
            .issue_pooled_access(RootSupply::new(self.pend, &ROOT), full, request, Fast)
            .unwrap();
        let (derived, _) =
            derive_pooled_access(parent, self.pend, &CHILD, byte, request, Fast).unwrap();
        assert_eq!(self.records.capacity().unwrap().free, records - 2);
        assert_eq!(edges.capacity().unwrap().free, edge_count - 1);
        let access = PREPARATION.prepare(derived, byte, request, Fast).unwrap();
        PREPARATION.cancel(access, Fast).unwrap();
        assert_eq!(PREPARATION.observe(), Ok(None));

        let root = match object
            .discover_root(self.pend, &mut RecordCursor::default(), records)
            .unwrap()
        {
            RecordDiscovery::Found(record) => record,
            _ => panic!("original Cell root"),
        };
        assert_eq!(root.pend_id(), parent.pend_id());
        parent.release().unwrap();
        assert_eq!(root.reclaim(Fast), Err(pend::Error::References));
        revoke.revoke().unwrap();
        derived.release().unwrap();
        let child = match self
            .pend
            .discover_child(&mut RecordCursor::default(), records)
            .unwrap()
        {
            RecordDiscovery::Found(record) => record,
            _ => panic!("original Cell child"),
        };
        assert_eq!(child.pend_id(), derived.pend_id());
        child.reclaim(Fast).unwrap();
        root.reclaim(Fast).unwrap();
        assert_eq!(self.records.capacity().unwrap().free, records);
        assert_eq!(edges.capacity().unwrap().free, edge_count);

        object.revoke(Fast).unwrap();
        assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = OBJECT.returned().unwrap().unwrap();
        let original = returned.take().unwrap();
        assert_eq!(original.id(), cell);
        original.release(Fast).ok().unwrap();
        returned.retire(Fast).unwrap();
        home.begin_close().unwrap();
        assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
        let mut material = None;
        unsafe { RETURN.retire(cell, &mut material, Fast) }.unwrap();
        let mut receipt = None;
        unsafe { material.unwrap().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
        receipt.acknowledge().unwrap();
        assert_eq!(tree.allowance.balance(), Ok(before));
        limen_server::metal::platform::boot::treaty::write(
            "PASS paged-cell-pend records=2 edge=1 prepared=1 original-refund=1\n",
        );
    }

    pub(super) fn refund(self) {
        refund_pool(
            self.records,
            self.group,
            self.source,
            &self.budget,
            &self.receipt,
            CELL_PEND_BASE,
        );
    }
}

/// Recover a root through its exact publishing origin.
pub(super) fn root(
    supply: &'static PendPool<CellPermit>,
    object: &cage::Published<CellObject>,
    original: PendId,
) -> PooledRecord<CellPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(supply, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Cell root must remain discoverable");
}

/// Recover the exact child from its actual supply.
pub(super) fn child(
    supply: &'static PendPool<CellPermit>,
    original: PendId,
) -> PooledRecord<CellPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original derived Cell record must remain discoverable");
}
