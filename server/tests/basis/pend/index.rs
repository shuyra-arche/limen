use super::{Index, PendLocator, UseTarget};
use crate::basis::pend::Error;

#[test]
fn terminal_ordinal_refuses_new_edges_without_consuming_index_capacity() {
    let mut children = Index::<PendLocator, 2>::new();
    children.last = u64::MAX - 1;
    assert_eq!(children.prepare().unwrap().ordinal, u64::MAX);
    assert!(matches!(
        children.prepare_after(1),
        Err(Error::OrdinalExhausted)
    ));
    assert!(children.is_empty());

    let mut uses = Index::<UseTarget, 2>::new();
    uses.last = u64::MAX;
    assert!(matches!(uses.prepare(), Err(Error::OrdinalExhausted)));
    assert!(uses.is_empty());
    assert_eq!(uses.last, u64::MAX);
}

#[test]
fn same_index_group_needs_a_prefix_before_any_publication() {
    let uses = Index::<UseTarget, 2>::new();
    let first = uses.prepare().unwrap();
    let repeated = uses.prepare().unwrap();
    let second = uses.prepare_after(1).unwrap();

    assert_eq!((first.index, first.ordinal), (0, 1));
    assert_eq!((repeated.index, repeated.ordinal), (0, 1));
    assert_eq!((second.index, second.ordinal), (1, 2));
    assert!(matches!(uses.prepare_after(2), Err(Error::Capacity)));
    assert!(uses.is_empty());
    assert_eq!(uses.last, 0);
}

#[test]
fn last_registered_use_can_settle_but_its_ordinal_cannot_return_to_the_free_pool() {
    use crate::{
        basis::pend::{CHAIN_TURNS, HOLDING_PINS, HoldingSlot, branch::Discovery},
        utils::{
            allocator::fund_pend_pool,
            identity::treaty::Generation,
            sync::{
                local,
                treaty::{TurnMode, TurnWorkspace},
            },
        },
    };
    use std::boxed::Box;

    local::supply::<12>();
    let funding = fund_pend_pool::<u8>();
    let pool = funding.supply;
    let place = &*Box::leak(Box::new(HoldingSlot::new()));
    let (holding, revoker) = pool.test_issue(place, 7).unwrap();
    let edges = pool.scope().edge_pool();
    let available = edges.capacity().unwrap().free;
    let target = UseTarget::new::<u8>(
        core::ptr::from_ref(place).addr(),
        Generation::FIRST,
        0usize,
        Generation::LAST,
    );
    let mut work = TurnWorkspace::<{ CHAIN_TURNS + 1 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    holding.plan(&mut plan).unwrap();
    let owner = plan
        .acquire(TurnMode::Slow, |held| {
            holding.pend.get(held).unwrap().uses().last = u64::MAX - 1;
            assert!(matches!(
                holding.pend.prepare_use_after(held, target, 1),
                Err(Error::OrdinalExhausted)
            ));
            let owner = holding.prepare_use(held, target).unwrap().publish(held);
            assert_eq!(owner.locator().target(held), Ok(Some(target)));
            assert_eq!(owner.locator().handoff_target(held), Err(Error::Protection));
            owner
        })
        .unwrap();
    assert_eq!(edges.capacity().unwrap().free, available - 1);
    // Complete while still open, so the only barrier to reissue is the
    // index's consumed ordinal. No usage capacity remains charged.
    let mut plan = work.plan_with_pins(&mut pins);
    holding.plan(&mut plan).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        let key = owner.locator();
        key.unregister(held).unwrap();
        let mut record = holding.pend.get(held).unwrap();
        assert!(record.uses().is_empty());
        assert_eq!(record.uses().last, u64::MAX);
        assert!(matches!(
            holding.prepare_use(held, target),
            Err(Error::OrdinalExhausted)
        ));
        assert_eq!(key.target(held), Ok(None));
        assert_eq!(key.unregister(held), Err(Error::Receiver));
    })
    .unwrap();
    drop(owner);
    assert_eq!(edges.capacity().unwrap().free, available);
    let sweep = revoker.revoke().unwrap();
    assert!(matches!(
        sweep.discover(TurnMode::Slow),
        Ok(Discovery::Settled)
    ));
    holding.release().unwrap();
    pool.test_record(holding.pend_id())
        .unwrap()
        .reclaim(TurnMode::Slow)
        .unwrap();
    funding.finish();
}
