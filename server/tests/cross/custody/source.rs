//! A source is issued independently of the lifetime of its Deck.
use super::{
    Binding, Error, Generation, NestStorage, Qualification, Residence, Source, TurnMode,
    TurnWorkspace, Use,
};
use crate::{
    basis::nest::{DeckId, DeckStorage, LinkStorage, MemoStorage, SpanStorage, ViewStorage},
    utils::sync::local,
};
use std::boxed::Box;

#[test]
fn failed_preparation_reuse_and_exhaustion_keep_the_original_source_history() {
    local::supply::<3>();
    let resident = || {
        &*Box::leak(Box::new(
            NestStorage::new(
                Box::leak(Box::new(SpanStorage::<0>::new())),
                Box::leak(Box::new(MemoStorage::<0>::new())),
                Box::leak(Box::new(ViewStorage::<0>::new())),
                Box::leak(Box::new(DeckStorage::<1>::new())),
                Box::leak(Box::new(LinkStorage::<1>::new())),
            )
            .unwrap(),
        ))
    };
    let nest = resident();
    let other = resident();
    let qualification = Box::leak(Box::new(Qualification::new()));
    let source = Box::leak(Box::new(Source::new(qualification)));
    let deck = nest
        .state
        .acquire(|state| state.next_deck(state.next_nest(nest).unwrap()).unwrap())
        .unwrap();
    // A claim must use the caller's position. A foreign candidate must
    // fail without consulting its lock or consuming a source generation.
    assert_eq!(
        other.state.acquire(|state| state.next_nest(nest)).unwrap(),
        Err(Error::Scope)
    );
    assert_eq!(
        Binding::claim(other, deck, source, 7, |_, _| panic!("foreign owner")),
        Err(Error::Gone)
    );
    let mut space = TurnWorkspace::<3>::new();
    let mut plan = space.plan();
    plan.insert(deck.state()).unwrap();
    source.plan(&mut plan).unwrap();
    let first = plan
        .acquire(TurnMode::Slow, |held| {
            let abandoned = source.prepare(held, deck).unwrap();
            let prepared = source.prepare(held, deck).unwrap();
            assert_eq!(abandoned.link(), prepared.link());
            assert_eq!(prepared.link().generation, Generation::FIRST);
            assert_eq!(prepared.link().source().qualification(), qualification.id());
            assert_eq!(
                prepared.link().source().slot.get(),
                core::ptr::from_ref(&*source).addr()
            );
            assert!(matches!(prepared.state(held), Err(Error::Gone)));
            prepared.publish(held, Residence::Starting(7));
            assert!(matches!(source.prepare(held, deck), Err(Error::Busy)));
            // The same source generation cannot be moved to another Deck.
            let parent = deck.nest().with_generation(Generation::LAST);
            let foreign = DeckId::at(parent, deck.directory_position());
            assert!(matches!(
                Binding::new(foreign, prepared.position()).state(held),
                Err(Error::Gone)
            ));
            prepared
        })
        .unwrap();
    assert_eq!(first.observe(), Ok(Use::Starting(7)));
    // A Seat already supplies the exact Deck. The retained position must
    // still distinguish reissue on that same Deck and permanent source.
    let retained = first.position();
    assert!(Binding::new(deck, retained) == first);
    let mut plan = space.plan();
    first.plan(&mut plan).unwrap();
    plan.acquire(TurnMode::Slow, |held| {
        assert!(matches!(first.take(held), Residence::Starting(7)));
        assert!(matches!(first.state(held), Err(Error::Gone)));
        let next = source.prepare(held, deck).unwrap();
        assert_eq!(first.link().deck(), next.link().deck());
        assert_eq!(first.link().source(), next.link().source());
        assert_ne!(first.link().generation, next.link().generation);
        next.publish(held, Residence::Starting(7));
        assert!(next != Binding::new(deck, retained));
        assert!(matches!(
            Binding::new(deck, retained).state(held),
            Err(Error::Gone)
        ));
        assert!(Binding::new(deck, next.position()).state(held).is_ok());
        assert!(matches!(first.state(held), Err(Error::Gone)));
        assert!(matches!(next.take(held), Residence::Starting(7)));
        held.access(&source.state).unwrap().generation = Some(Generation::LAST);
        assert!(matches!(source.prepare(held, deck), Err(Error::Exhausted)));
    })
    .unwrap();
    assert_eq!(first.observe(), Err(Error::Gone));
}
