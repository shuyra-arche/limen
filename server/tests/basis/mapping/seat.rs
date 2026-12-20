//! Prepared and published Seats belong to the same original Nest.
use super::{Error, MemberStorage, Seats};
use crate::basis::{
    mapping::{DeckStorage, LinkStorage, NestId, deck::Decks},
    unit::room_units,
};
use std::boxed::Box;

#[test]
fn both_profiles_retain_private_and_published_seats_to_their_own_exit() {
    let (_units, [first, second]) = room_units::<2>();
    for tracked in [false, true] {
        let mut decks = Decks::new(
            Box::leak(Box::new(DeckStorage::<1>::new())),
            Box::leak(Box::new(LinkStorage::<0>::new())),
        )
        .unwrap();
        let id = decks.next_id(NestId::unused()).unwrap();
        decks.publish(id, None);
        if tracked {
            let storage = Box::leak(Box::new(MemberStorage::<2>::new()));
            decks.seats = Seats::Tracked(storage.table(()).unwrap());
        }
        let original = decks.seats.reserve().unwrap();
        let rollback = decks.seats.reserve().unwrap();
        assert_eq!(decks.seat_count(), 2);
        if tracked {
            let positions = decks.seats.members().unwrap();
            assert!(positions.published_at(0).is_none());
            assert!(matches!(decks.seats.reserve(), Err(Error::Capacity)));
        }
        let key = decks.seats.publish(original, id, first);
        assert_eq!(key.is_some(), tracked);
        assert_eq!(decks.seat_count(), 2);
        decks.seats.cancel(rollback);
        assert_eq!(decks.seat_count(), 1);
        if tracked {
            assert_eq!(decks.seats.release(key, id, second), Err(Error::Gone));
            assert_eq!(decks.seat_count(), 1);
        }
        decks.seats.release(key, id, first).unwrap();
        assert_eq!(decks.seat_count(), 0);
        let pending = decks.seats.reserve().unwrap();
        let successor = decks.seats.publish(pending, id, first);
        if tracked {
            assert_eq!(key.unwrap().slot(), successor.unwrap().slot());
            assert_ne!(key, successor);
            assert_eq!(decks.seats.release(key, id, first), Err(Error::Gone));
            assert_eq!(decks.seat_count(), 1);
        }
        decks.seats.release(successor, id, first).unwrap();
        assert_eq!(decks.seat_count(), 0);
    }
}

#[test]
fn counted_seat_blocks_drain_after_the_private_reservation_rolls_back() {
    retained_preparation(false);
}

#[test]
fn tracked_reservation_blocks_drain_after_the_published_unit_leaves() {
    retained_preparation(true);
}

fn retained_preparation(tracked: bool) {
    use crate::{
        basis::mapping::{
            Phase,
            address::tests::{living, storage_with_decks},
        },
        utils::sync::treaty::{TurnMode::Slow, TurnWorkspace},
    };
    let (_units, [first, second]) = room_units::<2>();
    let nest = storage_with_decks::<0, 0, 2, 0>();
    if tracked {
        nest.track_members(Box::leak(Box::new(MemberStorage::<2>::new())))
            .unwrap();
    }
    living(nest, |parent| {
        let (id, other) = nest
            .state
            .acquire(|state| {
                let id = state.prepare_deck(parent).unwrap();
                state.publish_empty_deck(id);
                let other = state.prepare_deck(parent).unwrap();
                state.publish_empty_deck(other);
                assert_eq!(state.begin_deck_retirement(id), Err(Error::State));
                (id, other)
            })
            .unwrap();
        let binding = id;
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        plan.insert(&nest.state).unwrap();
        let (seat, private) = plan
            .acquire(Slow, |held| {
                let first = binding.prepare_seat(held, first).unwrap();
                let second = binding.prepare_seat(held, second).unwrap();
                (first.publish(held), second)
            })
            .unwrap();
        assert_eq!(nest.locate(parent).observe().unwrap().seats, 2);
        nest.state.acquire(|state| {
            // A private Seat retains the owner without appearing in the
            // shared dispatch set. A foreign Deck shares only the bank.
            if tracked {
                assert!(matches!(state.shared_members::<1>(id), Err(Error::Capacity)));
                assert!(matches!(state.shared_members::<2>(id), Ok(Seats::Tracked([Some(member), None])) if member == first));
                assert!(matches!(state.shared_members::<2>(other), Ok(Seats::Tracked([None, None]))));
            } else {
                assert!(matches!(state.shared_members::<0>(id), Ok(Seats::Counted(1))));
                assert!(matches!(state.shared_members::<0>(other), Ok(Seats::Counted(0))));
            }
        }).unwrap();
        if tracked {
            assert_eq!(nest.deck_member_at(id, 0), Ok(Some(first)));
            assert_eq!(nest.deck_member_at(id, 1), Ok(None));
            assert_eq!(nest.deck_member_at(other, 0), Ok(None));
        }
        nest.close_deck(other).unwrap();
        nest.retire_empty_deck(other).unwrap();
        nest.close_deck(id).unwrap();
        assert_eq!(nest.retire_empty_deck(id), Err(Error::Busy));
        let mut plan = work.plan();
        plan.insert(&nest.state).unwrap();
        plan.acquire(Slow, |held| {
            assert!(matches!(
                binding.prepare_seat(held, second),
                Err(Error::Shut)
            ));
            if tracked {
                seat.release(held, first).unwrap();
                let state = held.access(&nest.state).unwrap();
                assert!(!state.deck(id).unwrap().has_units());
                assert_eq!(state.begin_deck_retirement(id), Ok(Phase::Closing));
                private.cancel(held);
            } else {
                private.cancel(held);
                let state = held.access(&nest.state).unwrap();
                assert!(state.deck(id).unwrap().has_units());
                assert_eq!(state.begin_deck_retirement(id), Ok(Phase::Closing));
                seat.release(held, first).unwrap();
            }
        })
        .unwrap();
        assert_eq!(nest.locate(parent).observe().unwrap().seats, 0);
        nest.state
            .acquire(|state| {
                assert_eq!(state.begin_deck_retirement(id), Ok(Phase::Draining));
                state.close_deck(id).unwrap();
                assert_eq!(state.deck(id).unwrap().phase(), Phase::Draining);
            })
            .unwrap();
        nest.retire_empty_deck(id).unwrap();
        assert_eq!(nest.observe_deck(id), Err(Error::Gone));
    });
}
