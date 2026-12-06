use super::*;
use std::boxed::Box;
use crate::basis::pend::{
    BranchRevoker, HoldingAccess,
    holding::PositionRef,
};

// Only the old resident representation contracts still exercise this
// fixture entrance. No domain consumer can publish a resident branch.
impl<Permit: Copy + Send + Sync> DirectSlot<Permit> {
    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = PositionRef::new(self, None, 0).prepare(held)?;
        let reference = self.publish_record(held, permit, Ancestry::Private)?;
        let root = reference.locator();
        let holding = receiver.install(held, HeldPend(reference));
        Ok((holding, BranchRevoker::issued(root)))
    }
}

#[test]
fn terminal_generation_cannot_reissue_a_reclaimed_record() {
    let original = Box::leak(Box::new(DirectSlot::new()));
    let original: &'static DirectSlot<u8> = original;
    let issue = || -> Result<_, Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| original.publish(held, 7))?
    };
    let (first, _) = issue().unwrap();
    first.release().unwrap();
    original.reclaim(first.pend_id(), TurnMode::Slow).unwrap();
    original
        .state
        .acquire(|slot| slot.generation = Some(Generation::LAST))
        .unwrap();
    assert!(matches!(issue(), Err(Error::Exhausted)));
    assert_eq!(first.release(), Err(Error::Exhausted));
    original
        .state
        .acquire(|slot| {
            assert!(slot.ledger.get().is_none());
            assert!(slot.placement.is_vacant());
        })
        .unwrap();
}

#[test]
fn identity_and_locator_retain_their_compact_layout() {
    use core::mem::size_of;

    // Neither an optional identity nor an optional locator needs a separate
    // discriminant. The depth bound belongs to the actual ancestry walk.
    assert_eq!(size_of::<PendId>(), size_of::<(usize, NonZeroU64)>());
    assert_eq!(size_of::<Option<PendId>>(), size_of::<PendId>());
    assert_eq!(
        size_of::<PendLocator>(),
        size_of::<(&dyn ResidentStorage, NonZeroU64)>()
    );
    assert_eq!(size_of::<Option<PendLocator>>(), size_of::<PendLocator>());
}

#[test]
fn shared_supply_and_weak_location_are_send_and_sync() {
    fn check<T: Send + Sync>() {}

    check::<PendLocator>();
    check::<PendPool<u8>>();
    check::<DirectSlot<u8>>();
    check::<RecordSlot<u8>>();
}
