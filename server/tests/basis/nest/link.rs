use super::{Error, Link, LinkId, LinkStorage, Neighbours, Slot, Slots, Stage};
use crate::{
    basis::nest::{DeckId, NestId, PierId, QualificationId},
    utils::identity::treaty::{Generation, Key},
};
use core::num::NonZeroUsize;
use std::boxed::Box;

#[test]
fn close_rechecks_the_exact_link_before_touching_a_reused_position() {
    let mut links: Slots<Link> = Box::leak(Box::new(LinkStorage::<1>::new())).slots();
    let slot = Slot::new(0).unwrap();
    let nest = NestId {
        scope: 9,
        generation: Generation::FIRST,
    };
    let original = LinkId {
        deck: DeckId::at(nest, Key::new((), slot, Generation::FIRST)),
        source: PierId {
            qualification: QualificationId(NonZeroUsize::new(10).unwrap()),
            slot: NonZeroUsize::new(11).unwrap(),
        },
        generation: Generation::FIRST,
    };
    let install = |id| Link {
        id,
        stage: Stage::Attached,
        grant: None,
        links: Neighbours::EMPTY,
    };

    assert_eq!(links.close(slot, original), Err(Error::Gone));
    links.insert(slot, install(original));
    links.close(slot, original).unwrap();
    assert!(links[slot].stage == Stage::Closing);

    let successor = LinkId {
        generation: Generation::next(Some(original.generation)).unwrap(),
        ..original
    };
    links.remove(slot);
    assert_eq!(links.vacant(), Some(slot));
    links.insert(slot, install(successor));
    assert_eq!(links.close(slot, original), Err(Error::Gone));
    assert!(links[slot].stage == Stage::Attached);
    links.close(slot, successor).unwrap();
    assert!(links[slot].stage == Stage::Closing);
}
