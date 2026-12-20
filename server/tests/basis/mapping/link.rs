//! A Link keeps its Deck alive, even while either gate is closed.
use super::{Error, LinkId, Phase};
use crate::{
    basis::mapping::{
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
                let (_, phase, mut attached) = state.retained_links(deck).unwrap();
                assert_eq!(phase, Phase::Living);
                assert_eq!(attached.next(), Some(id));
                assert_eq!(attached.next(), None);
                assert!(!state.link(id).unwrap().2);
                (deck, other, id, slot)
            })
            .unwrap();
        nest.close_deck(first).unwrap();
        nest.state
            .acquire(|state| {
                let (_, phase, mut attached) = state.retained_links(first).unwrap();
                assert_eq!(phase, Phase::Closing);
                assert_eq!(attached.next(), Some(id));
                assert_eq!(attached.next(), None);
            })
            .unwrap();
        assert_eq!(nest.retire_empty_deck(first), Err(Error::Busy));
        nest.state
            .acquire(|state| {
                assert!(state.link(id).unwrap().2);
                // Draining rejects even a stale attempt before walking the Links.
                assert_eq!(state.retained_links(first).err(), Some(Error::Shut));
                state.detach_link(slot, id);
            })
            .unwrap();
        nest.retire_empty_deck(first).unwrap();
        let replacement = nest
            .state
            .acquire(|state| {
                let replacement = state.prepare_deck(parent).unwrap();
                assert_eq!(first.local().slot(), replacement.local().slot());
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
                assert!(!state.link(next).unwrap().2);
                assert_eq!(state.retained_links(first).err(), Some(Error::Gone));
                assert_eq!(state.retained_links(replacement).unwrap().1, Phase::Living);
                state.detach_link(slot, next);
                let successor = LinkId {
                    generation: Generation::next(Some(next.generation)).unwrap(),
                    ..next
                };
                state.attach_link(slot, successor, None);
                assert_eq!(state.close_link(slot, next), Err(Error::Gone));
                assert!(!state.link(successor).unwrap().2);
                state.close_link(slot, successor).unwrap();
                assert!(state.link(successor).unwrap().2);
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

#[test]
fn parent_closure_covers_every_link_without_overwriting_individual_requests() {
    let nest = storage_with_decks::<0, 0, 2, 4>();
    living(nest, |parent| {
        let (first, other, links, peer) = nest
            .state
            .acquire(|state| {
                let first = state.prepare_deck(parent).unwrap();
                state.publish_empty_deck(first);
                let other = state.prepare_deck(parent).unwrap();
                state.publish_empty_deck(other);
                let mut attach = |deck, source| {
                    let id = LinkId {
                        deck,
                        source: PierId {
                            qualification: QualificationId(NonZeroUsize::MIN),
                            slot: NonZeroUsize::new(source).unwrap(),
                        },
                        generation: Generation::FIRST,
                    };
                    let slot = state.prepare_link().unwrap();
                    state.attach_link(slot, id, None);
                    (slot, id)
                };
                let links = [1, 2, 3].map(|slot| attach(first, slot));
                let peer = attach(other, 4);
                let (slot, id) = links[1];
                state.close_link(slot, id).unwrap();
                for (_, original) in links {
                    assert_eq!(state.link(original).unwrap().2, original == id);
                }
                (first, other, links, peer)
            })
            .unwrap();
        assert_eq!(nest.retire_empty_deck(first), Err(Error::State));
        nest.close_deck(first).unwrap();
        nest.close_deck(first).unwrap();
        nest.state
            .acquire(|state| {
                let (_, phase, attached) = state.retained_links(first).unwrap();
                assert_eq!(phase, Phase::Closing);
                assert!(attached.eq(links.into_iter().rev().map(|(_, id)| id)));
                assert_eq!(
                    state.retained_links(peer.1.deck()).unwrap().1,
                    Phase::Living
                );
            })
            .unwrap();
        assert_eq!(nest.retire_empty_deck(first), Err(Error::Busy));
        nest.state
            .acquire(|state| {
                // The exact Link selected independently is still the only
                // individual close. The parent gate covers the whole list.
                for (slot, id) in links {
                    let (position, original, closing) = state.link(id).unwrap();
                    assert_eq!(position, slot);
                    assert!(closing);
                    assert_eq!(original.close_requested, id == links[1].1);
                }
                assert!(!state.link(peer.1).unwrap().2);
                assert_eq!(
                    state.finish_deck_custody(first, links[0].0),
                    Err(Error::Scope)
                );
                for (slot, id) in [links[1], links[2], links[0]] {
                    state.detach_link(slot, id);
                    assert!(matches!(state.link(id), Err(Error::Gone)));
                }
                assert!(!state.link(peer.1).unwrap().2);
                state.detach_link(peer.0, peer.1);
            })
            .unwrap();
        nest.retire_empty_deck(first).unwrap();
        nest.close_deck(other).unwrap();
        nest.retire_empty_deck(other).unwrap();
    });
}
