//! A Link keeps its Deck alive, even while either gate is closed.
use super::{Error, LinkId, Stage};
use crate::{
    basis::nest::{
        PierId, QualificationId,
        address::tests::{living, storage_with_decks},
    },
    utils::identity::treaty::Generation,
};
use core::num::NonZeroUsize;

#[test]
fn close_rechecks_both_original_endpoints_before_touching_a_reused_position() {
    let nest = storage_with_decks::<0, 0, 2, 1>();
    living(nest, |parent| {
        let (first, other, id, slot) = nest
            .state
            .acquire(|state| {
                let deck = state.prepare_deck(parent).unwrap();
                state.publish_empty_deck(deck);
                let other = state.prepare_deck(parent).unwrap();
                state.publish_empty_deck(other);
                let id = LinkId {
                    deck,
                    source: PierId {
                        qualification: QualificationId(NonZeroUsize::new(10).unwrap()),
                        slot: NonZeroUsize::new(11).unwrap(),
                    },
                    generation: Generation::FIRST,
                };
                let slot = state.prepare_link().unwrap();
                assert_eq!(state.close_link(slot, id), Err(Error::Gone));
                state.attach_link(slot, id, None);
                assert_eq!(state.prepare_link(), Err(Error::Capacity));
                assert_eq!(
                    state.close_link(slot, LinkId { deck: other, ..id }),
                    Err(Error::Gone)
                );
                let mut foreign = id;
                foreign.source.slot = NonZeroUsize::new(12).unwrap();
                assert_eq!(state.close_link(slot, foreign), Err(Error::Gone));
                assert!(state.link(id).unwrap().1.stage == Stage::Attached);
                (deck, other, id, slot)
            })
            .unwrap();
        nest.close_deck(first).unwrap();
        assert_eq!(nest.retire_empty_deck(first), Err(Error::Busy));
        nest.state
            .acquire(|state| {
                assert!(state.link(id).unwrap().1.stage == Stage::Closing);
                state.detach_link(slot, id);
            })
            .unwrap();
        nest.retire_empty_deck(first).unwrap();
        let replacement = nest
            .state
            .acquire(|state| {
                let replacement = state.prepare_deck(parent).unwrap();
                assert_eq!(
                    first.directory_position().slot(),
                    replacement.directory_position().slot()
                );
                assert_ne!(first, replacement);
                state.publish_empty_deck(replacement);
                let next = LinkId {
                    deck: replacement,
                    ..id
                };
                assert_eq!(state.prepare_link(), Ok(slot));
                state.attach_link(slot, next, None);
                // The same numeric Deck slot, Pier and source generation are insufficient.
                assert_eq!(state.close_link(slot, id), Err(Error::Gone));
                assert!(state.link(next).unwrap().1.stage == Stage::Attached);
                state.detach_link(slot, next);
                let successor = LinkId {
                    generation: Generation::next(Some(next.generation)).unwrap(),
                    ..next
                };
                state.attach_link(slot, successor, None);
                assert_eq!(state.close_link(slot, next), Err(Error::Gone));
                assert!(state.link(successor).unwrap().1.stage == Stage::Attached);
                state.close_link(slot, successor).unwrap();
                assert!(state.link(successor).unwrap().1.stage == Stage::Closing);
                state.detach_link(slot, successor);
                replacement
            })
            .unwrap();
        for deck in [replacement, other] {
            nest.close_deck(deck).unwrap();
            nest.retire_empty_deck(deck).unwrap();
        }
    });
}
