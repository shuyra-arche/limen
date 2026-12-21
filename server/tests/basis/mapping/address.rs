//! Exercise the local indices under a real published and retired Nest.
use super::{NestAddress, NestId, NestRange, State};
use crate::{
    basis::{
        cage::{CageStorage, ObjectProgress},
        mapping::{
            DeckStorage, LinkStorage, MemoStorage, NestClose, NestPublication, NestStorage,
            Progress, SpanStorage, ViewStorage,
        },
        pend::{HoldingSlot, RecordCursor, RecordDiscovery, RootSupply},
    },
    utils::{
        allocator::fund_pend_pool,
        sync::{local, treaty::TurnMode::Slow},
    },
};
use std::boxed::Box;

pub(in crate::basis::mapping) fn storage<const S: usize, const M: usize>()
-> &'static mut NestStorage {
    storage_with_decks::<S, M, 0, 0>()
}

pub(in crate::basis::mapping) fn storage_with_decks<
    const S: usize,
    const M: usize,
    const D: usize,
    const L: usize,
>() -> &'static mut NestStorage {
    storage_with_turns::<S, M, D, L, 12>()
}

pub(in crate::basis::mapping) fn storage_with_turns<
    const S: usize,
    const M: usize,
    const D: usize,
    const L: usize,
    const T: usize,
>() -> &'static mut NestStorage {
    local::supply::<T>();
    Box::leak(Box::new(
        NestStorage::new(
            Box::leak(Box::new(SpanStorage::<S>::new())),
            Box::leak(Box::new(MemoStorage::<M>::new())),
            Box::leak(Box::new(ViewStorage::<1>::new())),
            Box::leak(Box::new(DeckStorage::<D>::new())),
            Box::leak(Box::new(LinkStorage::<L>::new())),
        )
        .unwrap(),
    ))
}

pub(in crate::basis::mapping) fn published<T>(
    nest: &'static NestStorage,
    test: impl FnOnce(&mut State, NestId) -> T,
) -> T {
    living(nest, |id| {
        nest.state.acquire(|state| test(state, id)).unwrap()
    })
}

pub(in crate::basis::mapping) fn living<T>(
    nest: &'static NestStorage,
    test: impl FnOnce(NestId) -> T,
) -> T {
    with_management(nest, |publication| test(publication.locator.id()))
}

pub(in crate::basis::mapping) fn with_management<T>(
    nest: &'static NestStorage,
    test: impl FnOnce(&NestPublication) -> T,
) -> T {
    let funding = fund_pend_pool::<NestId>();
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let close = Box::leak(Box::new(NestClose::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let domain = NestRange::new(NestAddress::new(0), NestAddress::new(65536)).unwrap();
    let publication = nest
        .publish_empty(
            home.directory(),
            domain,
            RootSupply::new(funding.supply, receiver),
            close,
            Slow,
        )
        .unwrap();
    let outcome = test(&publication);
    let NestPublication {
        locator,
        management,
        object,
        ..
    } = publication;
    nest.shut_empty(management, Slow).unwrap();
    object.revoke(Slow).unwrap();
    assert!((0..16).any(|_| object.advance(Slow).unwrap() == ObjectProgress::Detached));
    let returned = close.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    assert_eq!(locator.advance_retirement(), Ok(Progress::Retired));
    owner.acknowledge(Slow).unwrap();
    let RecordDiscovery::Found(record) = returned
        .discover_root(funding.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original management root")
    };
    management.release().unwrap();
    record.reclaim(Slow).unwrap();
    returned.retire(Slow).unwrap();
    home.begin_close().unwrap();
    assert!(
        (0..16).any(
            |_| home.advance_close(Slow).unwrap() == crate::basis::cage::CloseProgress::Retired
        )
    );
    funding.finish();
    outcome
}
