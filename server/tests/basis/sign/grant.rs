use super::*;
use crate::{
    basis::{
        cage::{CageStorage, ObjectSlot},
        pend::RootSupply,
    },
    metal::{
        memory::allocator::fund_pend_pool, processor::executor::local, sync::treaty::TurnMode,
    },
};
use std::boxed::Box;

#[test]
fn terminal_tick_generation_refuses_founding_without_spending_supply() {
    local::supply::<8>();
    let funding = fund_pend_pool::<SignPermit>();
    let storage = Box::leak(Box::new(MaybeUninit::<Tick<1>>::uninit()));
    let index = Box::leak(Box::new(TickGrants::<2>::new()));
    let supply = Tick::with_grants(storage, index);
    let tick = supply.source();
    tick.state
        .acquire(|state| {
            state.grants_mut().unwrap().instance = Instance::Vacant {
                previous: Some(NonZeroU64::MAX),
            };
        })
        .unwrap();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object = Box::leak(Box::new(ObjectSlot::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let free = funding.records.capacity().unwrap().free;
    assert!(matches!(
        supply.create_tick(
            home.directory(),
            object,
            SignRights::ALL,
            RootSupply::new(funding.supply, receiver),
            TurnMode::Slow,
        ),
        Err(GrantError::Tick(TickError::IdentityExhausted))
    ));
    tick.state
        .acquire(|state| {
            let grants = state.grants().unwrap();
            assert!(grants.index.is_empty());
            assert!(matches!(
                grants.instance,
                Instance::Vacant {
                    previous: Some(NonZeroU64::MAX)
                }
            ));
        })
        .unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, free);
    funding.finish();
}
