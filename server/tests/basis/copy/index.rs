use super::{Generation, Key, Message, PositionState, Positions, QueueId, Slot};
use crate::basis::copy::{Bytes, Error, Payload, ProducerId, Publication};
use core::num::NonZeroU64;

fn append<const N: usize>(positions: &mut Positions<N>, id: QueueId, byte: u8) -> Key<QueueId> {
    let (slot, generation) = positions.candidate().unwrap().unwrap();
    let message = Payload::Inline(Bytes::from_slice(&[byte]).unwrap());
    positions.append(
        slot,
        generation,
        Message::Published(Publication {
            producer: ProducerId::Unit(crate::basis::unit::room_units::<1>().1[0]),
            payload: message,
        }),
    );
    Key::new(id, slot, generation)
}

#[test]
fn arbitrary_unlink_preserves_order_and_exact_generation() {
    let id = QueueId {
        position: 1,
        generation: Generation::FIRST,
    };
    let mut positions = Positions::<4>::new();
    positions.initialize();
    let a = append(&mut positions, id, 1);
    let b = append(&mut positions, id, 2);
    let c = append(&mut positions, id, 3);
    let d = append(&mut positions, id, 4);
    assert_eq!(positions.candidate(), Ok(None));
    assert_eq!(positions.remove(b), 1);
    let e = append(&mut positions, id, 5);
    assert_eq!(b.slot(), e.slot());
    assert_ne!(b.generation(), e.generation());
    assert!(matches!(positions.get(b), Err(Error::Gone)));
    assert_eq!(positions.remove(d), 1);
    for key in [a, c, e] {
        assert_eq!(positions.front(id), Some(key));
        assert_eq!(positions.remove(key), 1);
    }
    assert!(positions.is_empty());
}

#[test]
fn final_generation_is_not_recycled() {
    let id = QueueId {
        position: 1,
        generation: Generation::FIRST,
    };
    let mut positions = Positions::<2>::new();
    positions.initialize();
    let previous = Generation::try_from(NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap()).unwrap();
    positions.entries[0].generation = Some(previous);
    positions.entries[1].generation = Some(previous);
    let last = append(&mut positions, id, 1);
    let pending = append(&mut positions, id, 2);
    assert_eq!(last.slot(), Slot::new(0).unwrap());
    assert_eq!(last.generation(), Generation::LAST);
    assert_eq!(positions.remove(last), 1);
    assert!(matches!(positions.entries[0].state, PositionState::Retired));
    // One retired slot and one outstanding last-generation message are full.
    // The queue can report permanent exhaustion only after both have settled.
    assert_eq!(positions.candidate(), Ok(None));
    assert_eq!(positions.front(id), Some(pending));
    assert_eq!(positions.remove(pending), 1);
    assert_eq!(positions.candidate(), Err(Error::IdentityExhausted));
}
