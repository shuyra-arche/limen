use super::{Key, Message, Queue, QueueId, Slot, State};
use crate::{
    basis::copy::{Bytes, Error, Payload, ProducerId, Publication},
    utils::identity::treaty::Generation,
};

fn append<const N: usize>(state: &mut State<N>, id: QueueId, byte: u8) -> Key<QueueId> {
    let key = state.candidate().unwrap().unwrap();
    let message = Payload::Inline(Bytes::from_slice(&[byte]).unwrap());
    state.append(
        key,
        Message::Published(Publication {
            producer: ProducerId::Unit(crate::basis::unit::room_units::<1>().1[0]),
            payload: message,
        }),
    );
    state.bytes += 1;
    key.in_scope(id)
}

fn remove_one<const N: usize>(state: &mut State<N>, key: Key<QueueId>) {
    let bytes = state.bytes;
    state.remove(key);
    assert_eq!(state.bytes, bytes - 1);
}

#[test]
fn arbitrary_unlink_preserves_order_and_exact_generation() {
    let id = QueueId {
        position: 1,
        generation: Generation::FIRST,
    };
    let mut queue = Queue::<4>::new();
    let state = queue.0.get_mut();
    let a = append(state, id, 1);
    let b = append(state, id, 2);
    let c = append(state, id, 3);
    let d = append(state, id, 4);
    assert_eq!(state.candidate(), Ok(None));
    remove_one(state, b);
    let e = append(state, id, 5);
    assert_eq!(b.slot(), e.slot());
    assert_ne!(b.generation(), e.generation());
    assert!(matches!(state.entry(b), Err(Error::Gone)));
    remove_one(state, d);
    for key in [a, c, e] {
        assert_eq!(state.front(id), Some(key));
        remove_one(state, key);
    }
    assert!(state.positions.is_empty());
    assert!(state.order.is_empty());
    assert_eq!(state.bytes, 0);
}

#[test]
fn final_generation_is_not_recycled() {
    let id = QueueId {
        position: 1,
        generation: Generation::FIRST,
    };
    let mut queue = Queue::<2>::new();
    let state = queue.0.get_mut();
    state.positions.last_issue_at(0);
    state.positions.last_issue_at(1);
    let last = append(state, id, 1);
    let pending = append(state, id, 2);
    assert_eq!(last.slot(), Slot::new(0).unwrap());
    assert_eq!(last.generation(), Generation::LAST);
    remove_one(state, last);
    assert!(matches!(state.entry(last), Err(Error::Gone)));
    assert_eq!(state.positions.occupied(), 1);
    // One retired slot and one outstanding last-generation message are full.
    // The queue can report permanent exhaustion only after both have settled.
    assert_eq!(state.candidate(), Ok(None));
    assert_eq!(state.front(id), Some(pending));
    remove_one(state, pending);
    assert_eq!(state.candidate(), Err(Error::IdentityExhausted));
}

#[test]
fn last_queue_instance_can_close_but_never_reissue() {
    use crate::basis::copy::{CloseProgress, Limits};
    use crate::utils::sync::treaty::TurnMode::Slow;
    use core::num::NonZeroU64;

    crate::utils::sync::local::supply::<4>();
    let queue = std::boxed::Box::leak(std::boxed::Box::new(Queue::<1>::new()));
    let previous = Generation::try_from(NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap()).unwrap();
    queue.0.get_mut().instance.generation = Some(previous);
    let limits = Limits {
        message_bytes: 1,
        queued_bytes: 1,
    };
    let owner = queue.create(limits).unwrap();
    let id = owner.id();
    assert_eq!(id.generation, Generation::LAST);
    assert!(matches!(queue.create(limits), Err(Error::Conflict)));
    owner.begin_close().unwrap();
    assert_eq!(queue.advance_close(id, Slow), Ok(CloseProgress::Retired));
    assert_eq!(owner.begin_close(), Err(Error::Gone));
    assert!(matches!(
        queue.create(limits),
        Err(Error::IdentityExhausted)
    ));
}
