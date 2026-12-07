use super::{
    Association, AssociationId, AssociationStorage, Associations, Entry, Error, Slot, Stage,
};
use crate::{
    basis::nest::{ContextId, NestId, QualificationId, RequesterSlotId},
    metal::identity::treaty::{Generation, Key},
};
use core::num::NonZeroUsize;
use std::boxed::Box;

#[test]
fn close_rechecks_the_exact_link_before_touching_a_reused_position() {
    let mut links = Associations::new(Box::leak(Box::new(AssociationStorage::<1>::new()))).unwrap();
    let slot = Slot::new(0).unwrap();
    let nest = NestId {
        scope: 9,
        generation: Generation::FIRST,
    };
    let original = AssociationId {
        context: ContextId::at(nest, Key::new((), slot, Generation::FIRST)),
        source: RequesterSlotId {
            qualification: QualificationId(NonZeroUsize::new(10).unwrap()),
            slot: NonZeroUsize::new(11).unwrap(),
        },
        generation: Generation::FIRST,
    };
    let install = |id| {
        Entry::Retained(Association {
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

    let successor = AssociationId {
        generation: Generation::next(Some(original.generation)).unwrap(),
        ..original
    };
    links.records[slot.index()] = install(successor);
    assert_eq!(links.close(slot, original), Err(Error::Gone));
    assert!(links.original(slot).stage == Stage::Attached);
    links.close(slot, successor).unwrap();
    assert!(links.original(slot).stage == Stage::Closing);
}
