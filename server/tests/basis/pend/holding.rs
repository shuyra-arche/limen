use super::*;
use crate::utils::{allocator::fund_pend_pool, sync::local};
use std::boxed::Box;

impl<Permit: 'static> HoldingSlot<Permit> {
    pub(in crate::basis::pend) fn test_state(&self) -> &TurnLock<HoldingPosition> {
        &self.state
    }
}

#[test]
fn terminal_holding_generation_refuses_issue_without_consuming_record_capacity() {
    local::supply::<8>();
    let funding = fund_pend_pool::<u8>();
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let available = funding.records.capacity().unwrap().free;
    let (first, _) = funding.supply.test_issue(receiver, 7).unwrap();
    first.release().unwrap();
    funding
        .supply
        .test_record(first.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    receiver
        .state
        .acquire(|position| *position = HoldingPosition::EXHAUSTED)
        .unwrap();
    assert!(matches!(
        funding.supply.test_issue(receiver, 7),
        Err(Error::IdentityExhausted)
    ));
    assert!(
        receiver
            .state
            .acquire(|position| position.is_vacant())
            .unwrap()
    );
    assert_eq!(funding.records.capacity().unwrap().free, available);
    funding.finish();
}

#[test]
fn resolve_and_share_do_not_need_the_edge_supply_turn() {
    local::supply::<8>();
    let funding = fund_pend_pool::<u8>();
    let source = Box::leak(Box::new(HoldingSlot::new()));
    let target = Box::leak(Box::new(HoldingSlot::<u8>::new()));
    let (original, _) = funding.supply.test_issue(source, 7).unwrap();
    let mut work = TurnWorkspace::<2>::new();
    let mut pins = [const { None }; 1];
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan_authority(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(TurnMode::Slow, |held| original.resolve(held))
            .unwrap(),
        Ok(7)
    );

    // The private root has only its Node and holding position. Share adds
    // just the receiver; no Edge Pool Turn or edge allocation is admitted.
    let mut work = TurnWorkspace::<3>::new();
    let mut plan = work.plan_with_pins(&mut pins);
    original.plan_authority(&mut plan).unwrap();
    target.plan(&mut plan);
    let shared = plan
        .acquire(TurnMode::Slow, |held| {
            let receiver = target.prepare(held)?;
            original.deliver_to(held, receiver, DeliveryMode::Share)
        })
        .unwrap()
        .unwrap();
    assert_eq!(original.pend_id(), shared.pend_id());
    assert!(original.identity() == original.reference().identity());
    assert!(original.identity() != shared.identity());
    original.release().unwrap();
    // Same permit, new root at the same owner. The previous branch is
    // still live through the other holder.
    let (another, _) = funding.supply.test_issue(source, 7).unwrap();
    assert_ne!(another.pend_id(), original.pend_id());
    assert!(another.identity() != original.identity());
    assert_eq!(original.release(), Err(Error::Receiver));
    another.release().unwrap();
    funding
        .supply
        .test_record(another.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    // Reinstall the very same Pend at the very same owner.
    let mut plan = work.plan_with_pins(&mut pins);
    shared.plan_authority(&mut plan).unwrap();
    source.plan(&mut plan);
    let reinstalled = plan
        .acquire(TurnMode::Slow, |held| {
            let receiver = source.prepare(held)?;
            shared.deliver_to(held, receiver, DeliveryMode::Share)
        })
        .unwrap()
        .unwrap();
    assert_eq!(original.pend_id(), reinstalled.pend_id());
    assert!(original.identity() != reinstalled.identity());
    assert_eq!(original.release(), Err(Error::Receiver));
    reinstalled.release().unwrap();
    shared.release().unwrap();
    funding
        .supply
        .test_record(original.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    funding.finish();
}

#[test]
fn pooled_last_holding_settles_the_origin_before_returning_material() {
    use crate::{
        basis::pend::{
            DistributionGate, HoldingSlot, RecordCursor, RetirementProgress, Root, RootSupply,
        },
        utils::{allocator::with_pend_pool, sync::local},
    };

    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let owner = Box::leak(Box::new(Root::new()));
        let gate = Box::leak(Box::new(DistributionGate::new()));
        gate.open(Generation::FIRST);
        let receiver = Box::leak(Box::new(HoldingSlot::new()));
        let initial = RootSupply::new(supply, receiver);
        let free = material.capacity().unwrap().free;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        owner.plan(&mut plan);
        initial.plan(&mut plan);
        let (origin, root) = plan
            .acquire(TurnMode::Fast, |held| {
                let origin = owner.publish(held, gate, Generation::FIRST).unwrap();
                let index = origin.prepare_issue(held).unwrap();
                let (root, _) = initial.install(held, origin, index, 7u8).unwrap();
                (origin, root)
            })
            .unwrap();
        let original = root.pend_id();
        assert_eq!(material.capacity().unwrap().free, free - 1);

        root.with_borrow(TurnMode::Fast, |_| {
            let mut work = TurnWorkspace::<4>::new();
            let mut pins = [const { None }; 1];
            let mut plan = work.plan_with_pins(&mut pins);
            root.owner.plan(&mut plan);
            root.pend.plan_root_retirement(&mut plan).unwrap();
            plan.acquire(TurnMode::Fast, |held| {
                assert_eq!(
                    root.release_pooled_root_locked(held),
                    Err(Error::References)
                );
                assert_eq!(root.resolve(held), Ok(7u8));
            })
            .unwrap();
        })
        .unwrap();

        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        root.owner.plan(&mut plan);
        root.pend.plan_root_retirement(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            root.release_pooled_root_locked(held).unwrap();
            assert_eq!(root.release_locked(held), Err(Error::Exhausted));
            origin.revoke(held).unwrap();
            assert_eq!(origin.drained(held), Ok(true));
            origin.retire(held).unwrap();
        })
        .unwrap();
        assert_eq!(material.capacity().unwrap().free, free - 1);
        assert_eq!(
            supply.advance_detached_reclamation(&mut RecordCursor::default(), 64),
            Ok(RetirementProgress::Reclaimed(original))
        );
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn wrong_receiver_type_refuses_before_consuming_a_holding_or_record() {
    local::supply::<8>();
    let funding = fund_pend_pool::<u8>();
    let source = Box::leak(Box::new(HoldingSlot::new()));
    let wrong = Box::leak(Box::new(HoldingSlot::<u16>::new()));
    let (original, _) = funding.supply.test_issue(source, 7).unwrap();
    let free = funding.records.capacity().unwrap().free;
    let mut workspace = TurnWorkspace::<5>::new();
    let mut pins = [const { None }; 1];
    let mut plan = workspace.plan_with_pins(&mut pins);
    original.plan(&mut plan).unwrap();
    wrong.plan(&mut plan);
    funding.supply.plan_publication(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        for mode in [DeliveryMode::Share, DeliveryMode::Transfer] {
            let receiver = wrong.prepare(held).unwrap();
            assert!(matches!(
                original.deliver_to(held, receiver, mode),
                Err(Error::Receiver)
            ));
        }
        let receiver = wrong.prepare(held).unwrap();
        assert!(matches!(
            crate::basis::pend::dependency::derive(original, held, receiver, 3, funding.supply),
            Err(Error::Receiver)
        ));
        let receiver = wrong.prepare(held).unwrap();
        assert!(matches!(
            funding.supply.install_private(held, receiver, 7),
            Err(Error::Receiver)
        ));
        assert_eq!(original.resolve(held), Ok(7));
        assert!(held.access(&wrong.state).unwrap().is_vacant());
        assert_eq!(held.access(&wrong.state).unwrap().generation(), None);
    })
    .unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, free);
    original
        .with_borrow(TurnMode::Slow, |borrow| {
            assert_eq!(borrow.observe().unwrap().holdings, 1);
        })
        .unwrap();
    original.release().unwrap();
    funding
        .supply
        .test_record(original.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    funding.finish();
}

#[test]
fn vacant_preparation_cannot_consume_a_later_reservation() {
    local::supply::<8>();
    let funding = fund_pend_pool::<u8>();
    let destination = Box::leak(Box::new(HoldingSlot::<u8>::new()));
    let free = funding.records.capacity().unwrap().free;
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    destination.plan(&mut plan);
    funding.supply.plan_publication(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        let vacant = destination.prepare(held).unwrap();
        held.access(&destination.state)
            .unwrap()
            .reserve(Generation::FIRST);
        assert!(matches!(
            funding.supply.install_private(held, vacant, 7),
            Err(Error::Receiver)
        ));
        let original = held.access(&destination.state).unwrap();
        assert!(original.is_reserved());
        assert_eq!(original.generation(), Some(Generation::FIRST));
        original.cancel_reservation();
    })
    .unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, free);
    funding.finish();
}

#[test]
fn cancelling_a_reservation_consumes_its_generation_and_protects_the_next_one() {
    let mut position = HoldingPosition::EMPTY;
    let first = position.next_generation().unwrap();
    position.reserve(first);
    assert_eq!(position.next_generation(), Err(Error::Installed));
    assert!(matches!(position.withdraw(first), Err(Error::Exhausted)));
    position.cancel_reservation();
    let second = position.next_generation().unwrap();
    assert_ne!(first, second);
    position.reserve(second);
    assert!(matches!(position.withdraw(first), Err(Error::Receiver)));
    assert!(position.is_reserved());
    assert_eq!(position.generation(), Some(second));
    position.cancel_reservation();
    assert!(position.is_vacant());
}
