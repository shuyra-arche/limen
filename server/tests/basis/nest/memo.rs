//! Compact endpoint keys still resolve to one exact original relation.
use super::{Error, MemoStorage, NestId, Regions, ViewId};
use crate::{
    basis::nest::{DeckId, ProtectCompletion, ProtectId, ProtectOutcome, ViewStorage},
    utils::{
        identity::treaty::{Generation, Key, Slot},
        sync::{
            local,
            treaty::{TurnMode, TurnWorkspace},
        },
    },
};
use std::boxed::Box;

fn view() -> ViewId {
    let nest = NestId {
        scope: 1,
        generation: Generation::FIRST,
    };
    let successor = NestId {
        generation: Generation::next(Some(nest.generation)).unwrap(),
        ..nest
    };
    let position = Key::new((), Slot::new(0).unwrap(), Generation::FIRST);
    let deck = DeckId::at(nest, position);
    let memos = Regions::new(&mut Box::leak(Box::new(MemoStorage::<1>::new())).0).unwrap();
    let views = Box::leak(Box::new(ViewStorage::<1>::new()))
        .table()
        .unwrap();
    let memo = memos.prepare(nest).unwrap();
    assert_eq!(
        ViewId::prepare(&views, memo, DeckId::at(successor, position)),
        Err(Error::Scope)
    );
    let id = ViewId::prepare(&views, memo, deck).unwrap();
    assert_eq!(id.memo(), memo);
    assert_eq!(id.deck(), deck);
    id
}

#[test]
fn completion_preserves_only_the_exact_original_projection_and_revision() {
    local::supply::<8>();
    let first = ProtectId {
        view: view(),
        revision: 2,
    };
    let next = ProtectId {
        revision: 3,
        ..first
    };
    let position = ProtectCompletion::new();
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    position.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        position.attach(held, first, ()).unwrap();
        assert_eq!(position.attach(held, next, ()), Err(Error::Busy));
        assert_eq!(position.pending(held, next), Err(Error::State));
    })
    .unwrap();
    assert_eq!(position.observe(first), Ok(None));
    assert_eq!(position.observe(next), Err(Error::Gone));
    let result = ProtectOutcome::Withdrawn(first);
    let mut plan = work.plan();
    position.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| position.complete(held, result))
        .unwrap();
    assert_eq!(position.observe(next), Err(Error::Gone));
    assert_eq!(
        position.acknowledge(ProtectOutcome::Applied(first)),
        Err(Error::Gone)
    );
    assert_eq!(position.observe(first), Ok(Some(result)));
    position.acknowledge(result).unwrap();
    assert_eq!(position.observe(first), Err(Error::Gone));
}
