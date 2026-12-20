//! Actual pooled management admission and independent retirement.
use super::*;
use crate::{
    basis::{
        cage::{self, CageStorage, ObjectProgress},
        mapping::{
            DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage, MemoStorage,
            Progress, SpanStorage, ViewStorage,
        },
        pend::{self, HoldingSlot, RecordCursor, RecordDiscovery},
    },
    utils::{
        allocator::{fund_pend_pool, treaty::pool::Error as PoolError},
        identity::treaty::Generation,
        sync::local,
    },
};
use limen_treaty::model::NestAddress;
use std::{boxed::Box, vec::Vec};

impl crate::basis::mapping::DeckId {
    pub(crate) fn test_at(nest: NestId, key: crate::utils::identity::treaty::Key<()>) -> Self {
        Self::at(nest, key)
    }

    pub(crate) fn with_parent(self, parent: NestId) -> Self {
        Self::at(parent, self.local())
    }
}

impl NestId {
    /// Real, distinct resident coordinates for tests of pure identity rules.
    pub(crate) fn unused() -> Self {
        let storage = Box::leak(Box::new(
            NestStorage::new(
                Box::leak(Box::new(SpanStorage::<0>::new())),
                Box::leak(Box::new(MemoStorage::<0>::new())),
                Box::leak(Box::new(ViewStorage::<0>::new())),
                Box::leak(Box::new(DeckStorage::<0>::new())),
                Box::leak(Box::new(LinkStorage::<0>::new())),
            )
            .unwrap(),
        ));
        Self::at(storage, Generation::FIRST)
    }

    pub(crate) fn with_generation(self, generation: Generation) -> Self {
        Self::at(self.storage(), generation)
    }
}

#[test]
fn management_shortage_preserves_publication_and_returned_origin_recovers_root() {
    local::supply::<8>();
    let funding = fund_pend_pool::<NestId>();
    let nest = Box::leak(Box::new(
        NestStorage::new(
            Box::leak(Box::new(SpanStorage::<0>::new())),
            Box::leak(Box::new(MemoStorage::<0>::new())),
            Box::leak(Box::new(ViewStorage::<0>::new())),
            Box::leak(Box::new(DeckStorage::<0>::new())),
            Box::leak(Box::new(LinkStorage::<0>::new())),
        )
        .unwrap(),
    ));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let close = Box::leak(Box::new(NestClose::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let domain = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
    let available = funding.records.capacity().unwrap().free;
    let mut occupied = Vec::new();
    for _ in 0..available {
        let mut slot = None;
        funding.records.reserve(&mut slot).unwrap();
        occupied.push(slot.unwrap());
    }
    assert!(matches!(
        nest.publish_empty(
            home.directory(),
            domain,
            RootSupply::new(funding.supply, receiver),
            close,
            TurnMode::Slow,
        ),
        Err(Error::Pend(pend::Error::Pool(PoolError::Full)))
    ));
    assert_eq!(close.original(), Ok(None));
    assert_eq!(
        nest.state.acquire(|state| state.entry.generation.is_none()),
        Ok(true)
    );
    assert_eq!(funding.records.capacity().unwrap().free, 0);
    for slot in occupied {
        slot.cancel().ok().unwrap();
    }
    let NestPublication {
        locator,
        management,
        object,
        ..
    } = nest
        .publish_empty(
            home.directory(),
            domain,
            RootSupply::new(funding.supply, receiver),
            close,
            TurnMode::Slow,
        )
        .unwrap();
    let id = locator.id();
    let stale = nest.locate(id.with_generation(Generation::LAST));
    assert_eq!(stale.observe(), Err(Error::Gone));
    assert_eq!(stale.advance_retirement(), Err(Error::Gone));
    let foreign = nest.locate(NestId::unused());
    assert_eq!(foreign.observe(), Err(Error::Gone));
    assert_eq!(foreign.advance_retirement(), Err(Error::Gone));
    nest.state
        .acquire(|state| {
            let current = state.nest(id).unwrap();
            // The root-backed profile can continue an existing Span
            // while Closing. The explicit window below cannot.
            let mut last = Nest {
                origin: current.origin,
                layout: crate::basis::nest::Layout::new(None),
                phase: Phase::Living,
            };
            last.close();
            assert!(last.allows_continuation());
            assert_eq!(last.begin_drain(1), Err(Error::Busy));
            last.begin_drain(0).unwrap();
            assert!(!last.allows_continuation());
            last.close();
            assert_eq!(last.phase, Phase::Draining);
        })
        .unwrap();
    assert_eq!(locator.observe().unwrap().domain, Some(domain));
    assert_eq!(funding.records.capacity().unwrap().free + 1, available);
    assert_eq!(locator.advance_retirement(), Err(Error::State));
    assert_eq!(locator.observe().unwrap().phase, Phase::Living);
    nest.shut_empty(management, TurnMode::Slow).unwrap();
    assert_eq!(locator.observe().unwrap().phase, Phase::Closing);
    nest.state
        .acquire(|state| assert!(!state.nest(id).unwrap().allows_continuation()))
        .unwrap();
    object.revoke(TurnMode::Slow).unwrap();
    assert!((0..16).any(|_| object.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached));
    let returned = close.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    owner.shut(TurnMode::Slow).unwrap();
    assert_eq!(locator.advance_retirement(), Ok(Progress::Retired));
    assert_eq!(locator.advance_retirement(), Err(Error::Gone));
    nest.state
        .acquire(|state| {
            assert!(state.entry.generation.is_some());
            assert_eq!(
                state.next_nest(nest).unwrap().generation(),
                Generation::next(Some(id.generation())).unwrap()
            );
        })
        .unwrap();
    owner.acknowledge(TurnMode::Slow).unwrap();
    assert_eq!(locator.observe(), Err(Error::Gone));
    assert!(matches!(
        returned.retire(TurnMode::Slow),
        Err(cage::Error::Pend(pend::Error::References))
    ));
    let RecordDiscovery::Found(record) = returned
        .discover_root(funding.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original management root remains discoverable after Nest retirement");
    };
    assert_eq!(record.pend_id(), management.pend_id());
    assert_eq!(record.reclaim(TurnMode::Slow), Err(pend::Error::Installed));
    management.release().unwrap();
    record.reclaim(TurnMode::Slow).unwrap();
    returned.retire(TurnMode::Slow).unwrap();
    assert_eq!(funding.records.capacity().unwrap().free, available);
    funding.finish();
}

#[test]
fn deck_issue_and_derivation_settle_the_original_typed_pool() {
    use crate::basis::mapping::{DeckOperation, DeckRights};

    let other = crate::basis::mapping::address::tests::storage::<0, 0>();
    let management = fund_pend_pool::<NestId>();
    let decks = fund_pend_pool::<DeckPermit>();
    let nest = Box::leak(Box::new(
        NestStorage::new(
            Box::leak(Box::new(SpanStorage::<0>::new())),
            Box::leak(Box::new(MemoStorage::<0>::new())),
            Box::leak(Box::new(ViewStorage::<0>::new())),
            Box::leak(Box::new(DeckStorage::<1>::new())),
            Box::leak(Box::new(LinkStorage::<2>::new())),
        )
        .unwrap(),
    ));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let close = Box::leak(Box::new(NestClose::new()));
    let receiver = Box::leak(Box::new(HoldingSlot::new()));
    let deck_close = Box::leak(Box::new(DeckClose::new()));
    let deck_receiver = Box::leak(Box::new(HoldingSlot::new()));
    let child_receiver = Box::leak(Box::new(HoldingSlot::new()));
    let domain = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
    let original = nest
        .publish_empty(
            home.directory(),
            domain,
            RootSupply::new(management.supply, receiver),
            close,
            TurnMode::Slow,
        )
        .unwrap();
    let available = decks.records.capacity().unwrap().free;
    let appointment =
        || DeckPublication::new(RootSupply::new(decks.supply, deck_receiver), deck_close);
    // A first Deck grant names its exact parent. A different caller's
    // Nest slot must be rejected before either close position changes.
    let wrong_home = Box::leak(Box::new(NestClose::new()));
    let destination = NestDestination::new(home.directory(), wrong_home);
    let candidate = nest
        .state
        .acquire(|state| state.next_deck(original.locator.id()).unwrap())
        .unwrap();
    let mut work = TurnWorkspace::<10>::new();
    let mut plan = work.plan();
    let first = appointment();
    first.plan(&mut plan);
    destination.plan(&mut plan);
    plan.insert(&other.state).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        assert!(matches!(
            first.publish_first(
                other,
                destination,
                held,
                DeckPermit::fixed_management(candidate)
            ),
            Err(Error::Scope)
        ));
    })
    .unwrap();
    assert_eq!(deck_close.original(), Ok(None));
    assert_eq!(wrong_home.original(), Ok(None));
    assert_eq!(decks.records.capacity().unwrap().free, available);
    let mut occupied = Vec::new();
    for _ in 0..available {
        let mut slot = None;
        decks.records.reserve(&mut slot).unwrap();
        occupied.push(slot.unwrap());
    }
    assert!(matches!(
        nest.create_empty_deck(original.management, appointment(), TurnMode::Slow),
        Err(Error::Pend(pend::Error::Pool(PoolError::Full)))
    ));
    assert_eq!(deck_close.original(), Ok(None));
    assert_eq!(decks.records.capacity().unwrap().free, 0);
    for slot in occupied {
        slot.cancel().ok().unwrap();
    }
    let (id, grant, _) = nest
        .create_empty_deck(original.management, appointment(), TurnMode::Slow)
        .unwrap();
    // Two live first issues have the same generation. Neither the Nest
    // nor Deck duty may act on the other owner, including acknowledgement
    // of a Deck that does not even exist at the foreign position.
    crate::basis::mapping::address::tests::living(other, |foreign| {
        let current = original.locator.id();
        assert_eq!(current.generation(), foreign.generation());
        assert_ne!(current, foreign);
        // Preparing an input fixes its endpoints, without yet admitting
        // the Memo. Never rebase a foreign key on the grant's parent.
        use crate::basis::{
            mapping::{MemoId, ProjectRequest},
            material::Rights,
        };
        let key = id.local();
        let memo = MemoId::at(current, key);
        let request = ProjectRequest::new(memo, id, grant, Rights::READ).unwrap();
        assert_eq!((request.memo(), request.deck()), (memo, id));
        for parent in [
            foreign,
            current.with_generation(Generation::next(Some(current.generation())).unwrap()),
        ] {
            let other_memo = MemoId::at(parent, key);
            assert!(matches!(
                ProjectRequest::new(other_memo, id, grant, Rights::READ),
                Err(Error::Scope)
            ));
        }
        assert_eq!(other.locate(current).observe(), Err(Error::Gone));
        assert_eq!(
            other.shut_empty(original.management, TurnMode::Slow),
            Err(Error::Gone)
        );
        assert_eq!(nest.locate(foreign).observe(), Err(Error::Gone));
        assert_eq!(close.shut(foreign, TurnMode::Slow), Err(Error::Gone));
        assert_eq!(close.acknowledge(foreign, TurnMode::Slow), Err(Error::Gone));
        assert_eq!(
            deck_close.shut(other, id, TurnMode::Slow),
            Err(Error::Scope)
        );
        assert_eq!(
            deck_close.acknowledge(other, id, TurnMode::Slow),
            Err(Error::Scope)
        );
        assert_eq!(deck_close.original(), Ok(Some(id)));
        assert_eq!(close.original(), Ok(Some(current)));
        assert_eq!(original.locator.observe().unwrap().phase, Phase::Living);
        assert_eq!(
            other.locate(foreign).observe().unwrap().phase,
            Phase::Living
        );
    });
    // The empty and multiple cases both block a sole-source withdrawal.
    // With exactly one Link, a stale expected identity must fail as Gone.
    nest.state
        .acquire(|state| {
            use crate::basis::mapping::{LinkId, PierId, QualificationId};
            use core::num::NonZeroUsize;
            let first = LinkId {
                deck: id,
                source: PierId {
                    qualification: QualificationId(NonZeroUsize::MIN),
                    slot: NonZeroUsize::MIN,
                },
                generation: Generation::FIRST,
            };
            let other = LinkId {
                source: PierId {
                    slot: NonZeroUsize::new(2).unwrap(),
                    ..first.source
                },
                ..first
            };
            assert_eq!(state.sole_link(id, first), Ok(None));
            let a = state.prepare_link().unwrap();
            state.attach_link(a, first, None);
            assert_eq!(state.sole_link(id, first), Ok(Some(a)));
            assert_eq!(state.sole_link(id, other), Err(Error::Gone));
            let b = state.prepare_link().unwrap();
            state.attach_link(b, other, None);
            assert_eq!(state.sole_link(id, first), Ok(None));
            assert_eq!(state.link(first).unwrap().0, a);
            state.detach_link(b, other);
            assert_eq!(state.sole_link(id, first), Ok(Some(a)));
            state.detach_link(a, first);
        })
        .unwrap();
    let (child, _) = original
        .locator
        .derive_deck(
            grant,
            decks.supply,
            child_receiver,
            DeckRights::only(DeckOperation::Inspect),
            TurnMode::Slow,
        )
        .unwrap();
    assert_eq!(decks.records.capacity().unwrap().free + 2, available);
    assert_eq!(
        nest.inspect_deck(child, TurnMode::Slow).unwrap().phase,
        Phase::Living
    );
    assert_eq!(
        nest.close_deck_authorized(child, TurnMode::Slow),
        Err(Error::Scope)
    );
    original.object.seal(TurnMode::Slow).unwrap();
    assert_eq!(
        nest.inspect_deck(child, TurnMode::Slow).unwrap().phase,
        Phase::Living
    );
    nest.close_deck_authorized(grant, TurnMode::Slow).unwrap();
    nest.retire_empty_deck(id).unwrap();
    deck_close.acknowledge(nest, id, TurnMode::Slow).unwrap();
    child.release().unwrap();
    grant.release().unwrap();
    decks
        .child(child.pend_id())
        .reclaim(TurnMode::Slow)
        .unwrap();
    decks
        .root(&original.object, grant.pend_id())
        .reclaim(TurnMode::Slow)
        .unwrap();
    assert_eq!(decks.records.capacity().unwrap().free, available);
    // Sealing the directory rejects distribution. The same identity
    // remains observable, but revoking the grant must also deny closure.
    assert!(matches!(
        nest.create_empty_deck(original.management, appointment(), TurnMode::Slow),
        Err(Error::Pend(pend::Error::DistributionClosed))
    ));
    assert_eq!(deck_close.original(), Ok(None));
    original.revoker.revoke().unwrap();
    assert_eq!(
        nest.shut_empty(original.management, TurnMode::Slow),
        Err(Error::Pend(pend::Error::Revoked))
    );
    assert_eq!(original.locator.observe().unwrap().phase, Phase::Living);
    assert_eq!(decks.records.capacity().unwrap().free, available);
    original.management.release().unwrap();
    original.object.revoke(TurnMode::Slow).unwrap();
    assert!(
        (0..16)
            .any(|_| original.object.advance(TurnMode::Slow).unwrap() == ObjectProgress::Detached)
    );
    let returned = close.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    owner.shut(TurnMode::Slow).unwrap();
    assert_eq!(original.locator.advance_retirement(), Ok(Progress::Retired));
    owner.acknowledge(TurnMode::Slow).unwrap();
    let RecordDiscovery::Found(record) = returned
        .discover_root(management.supply, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("original Management record");
    };
    record.reclaim(TurnMode::Slow).unwrap();
    returned.retire(TurnMode::Slow).unwrap();
    decks.finish();
    management.finish();
}

#[test]
fn exhausted_storage_rejects_publication_and_late_directory_installation() {
    use crate::basis::mapping::MemberStorage;
    let mut storage = NestStorage::new(
        Box::leak(Box::new(SpanStorage::<0>::new())),
        Box::leak(Box::new(MemoStorage::<0>::new())),
        Box::leak(Box::new(ViewStorage::<0>::new())),
        Box::leak(Box::new(DeckStorage::<0>::new())),
        Box::leak(Box::new(LinkStorage::<0>::new())),
    )
    .unwrap();
    storage.state.get_mut().entry.generation = Some(Generation::LAST);
    assert!(matches!(
        storage.track_members(Box::leak(Box::new(MemberStorage::<1>::new()))),
        Err(Error::State)
    ));
    let storage = &*Box::leak(Box::new(storage));
    local::supply::<8>();
    assert_eq!(
        storage
            .state
            .acquire(|state| state.next_nest(storage))
            .unwrap(),
        Err(Error::Exhausted)
    );
}
