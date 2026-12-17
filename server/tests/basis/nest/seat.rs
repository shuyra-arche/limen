//! Prepared and published Seats belong to the same original Nest.
use super::{Error, GenerationTable, MemberStorage, Seats};
use crate::basis::{
    nest::{DeckStorage, LinkStorage, NestId, deck::Decks},
    unit::room_units,
};
use crate::utils::identity::treaty::Generation;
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
        let id = decks
            .next_id(NestId {
                scope: 7,
                generation: Generation::FIRST,
            })
            .unwrap();
        decks.publish(id, None);
        if tracked {
            let storage = Box::leak(Box::new(MemberStorage::<2>::new()));
            decks.seats = Seats::Tracked(GenerationTable::new((), &mut storage.0).unwrap());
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
