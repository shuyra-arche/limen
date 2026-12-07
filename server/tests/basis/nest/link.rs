use super::{Entry, Error, Link, LinkId, LinkStorage, Links, Slot, Stage};
use crate::{
    basis::nest::{DeckId, NestId, PierId, QualificationId},
    metal::identity::treaty::{Generation, Key},
};
use core::num::NonZeroUsize;
use std::boxed::Box;

#[test]
fn close_rechecks_the_exact_link_before_touching_a_reused_position() {
    let mut links = Links::new(Box::leak(Box::new(LinkStorage::<1>::new()))).unwrap();
    let slot = Slot::new(0).unwrap();
    let nest = NestId {
        scope: 9,
        generation: Generation::FIRST,
    };
    let original = LinkId {
        context: DeckId::at(nest, Key::new((), slot, Generation::FIRST)),
        source: PierId {
            qualification: QualificationId(NonZeroUsize::new(10).unwrap()),
            slot: NonZeroUsize::new(11).unwrap(),
        },
        generation: Generation::FIRST,
    };
    let install = |id| {
        Entry::Retained(Link {
            id,
            stage: Stage::Attached,
            grant: None,
            previous: None,
            next: None,
        })
    };

    assert_eq!(links.close(slot, original), Err(Error::Gone));
    links.records[slot.index()] = install(original);
    links.close(slot, original).unwrap();
    assert!(links.original(slot).stage == Stage::Closing);

    let successor = LinkId {
        generation: Generation::next(Some(original.generation)).unwrap(),
        ..original
    };
    links.records[slot.index()] = install(successor);
    assert_eq!(links.close(slot, original), Err(Error::Gone));
    assert!(links.original(slot).stage == Stage::Attached);
    links.close(slot, successor).unwrap();
    assert!(links.original(slot).stage == Stage::Closing);
}
