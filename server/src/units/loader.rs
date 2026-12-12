//! Ordinary construction after the first handoff. Only the dispatcher
//! withdraws the private tree, after the actual User has left its stack.
use crate::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        pend::{
            BranchRevoker, HoldingAccess, HoldingSlot, PendPool, RecordCursor, RecordDiscovery,
            RootSupply,
        },
        unit::{End, PublishedUnit, UnitCustody, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        continuation::{Current, UnitPool},
        founding::create_user_local,
    },
    entry::{boot::KernelRoot, hook},
    utils::sync::treaty::TurnMode::Fast,
};
use metal::processor::treaty::user::Image;

pub struct Destination {
    cage: CageStorage,
    controller: CageStorage,
    position: ObjectSlot<UnitCustody>,
    stop: HoldingSlot<UnitPermit>,
}
impl Destination {
    pub const fn new() -> Self {
        Self {
            cage: CageStorage::new(),
            controller: CageStorage::new(),
            position: ObjectSlot::new(),
            stop: HoldingSlot::new(),
        }
    }
    /// # Safety
    /// The Loader retains an initialized immutable program, its private
    /// backing and both switch paths. The target is paused on this CPU.
    /// Construction is exclusive until the returned owner submits its Unit.
    #[inline(never)]
    pub unsafe fn load(
        &'static self,
        current: &mut Current,
        root: &'static mut KernelRoot,
        image: Image,
        records: &'static PendPool<UnitPermit>,
    ) -> Loaded {
        current.occupancy().expect("running Loader");
        let cage = self.cage.create().unwrap();
        let controller = self.controller.create().unwrap();
        let binding = root.custody.execution_binding();
        unsafe { root.custody.resume_local() }.unwrap();
        let unit = unsafe {
            create_user_local(
                current.units,
                hook::user(image),
                binding,
                root.permit,
                cage.reference(),
            )
        };
        unsafe { root.custody.pause_local() }.unwrap();
        let id = unit.unwrap();
        let object = current
            .units
            .publish_in(id, controller.directory(), &self.position, Fast)
            .unwrap();
        let stop = object
            .issue_permit(
                current.units,
                UnitRights::STOP,
                RootSupply::new(records, &self.stop),
                Fast,
            )
            .unwrap();
        Loaded {
            root,
            id,
            cage,
            controller,
            object,
            stop,
            records,
            position: &self.position,
        }
    }
}
impl Default for Destination {
    fn default() -> Self {
        Self::new()
    }
}

#[must_use]
pub struct Loaded {
    pub(crate) root: &'static mut KernelRoot,
    pub(crate) id: UnitId,
    cage: CageOwner,
    controller: CageOwner,
    object: PublishedUnit,
    stop: (HoldingAccess<UnitPermit>, BranchRevoker),
    records: &'static PendPool<UnitPermit>,
    position: &'static ObjectSlot<UnitCustody>,
}
impl Loaded {
    pub fn stop(&self) -> HoldingAccess<UnitPermit> {
        self.stop.0
    }
    pub fn id(&self) -> UnitId {
        self.id
    }

    /// # Safety
    /// Exact terminal Leave and End have settled. No other user can
    /// enter the tree. Both switch paths stay retained through withdrawal.
    #[inline(never)]
    pub unsafe fn retire(self, units: &UnitPool) -> End {
        let end = self.object.reap(units, Fast).unwrap();
        self.stop.1.revoke().unwrap();
        self.stop.0.release().unwrap();
        let publication = self.object.publication();
        publication.revoke(Fast).unwrap();
        assert!((0..32).any(|_| publication.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        loop {
            match publication
                .discover_root(self.records, &mut cursor, 64)
                .unwrap()
            {
                RecordDiscovery::Found(record) => record.reclaim(Fast).unwrap(),
                RecordDiscovery::More => (),
                RecordDiscovery::End => break,
            }
        }
        let returned = self.position.returned().unwrap().unwrap();
        assert_eq!(returned.take().unwrap().unit(), self.id);
        returned.retire(Fast).unwrap();
        for owner in [self.cage, self.controller] {
            owner.begin_close().unwrap();
            assert!((0..64).any(|_| owner.advance_close(Fast).unwrap() == CloseProgress::Retired));
        }
        unsafe { self.root.retire_user() };
        end
    }
}
