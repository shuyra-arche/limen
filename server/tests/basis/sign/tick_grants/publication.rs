//! Drive the original publisher to its prepaid return position.
use super::limen_server::{
    basis::cage::{ObjectProgress, ObjectSlot, Published, ReturnedObject},
    metal::sync::treaty::TurnMode::Slow,
};

pub(super) fn detach<T: Send>(
    object: &Published<T>,
    slot: &'static ObjectSlot<T>,
) -> ReturnedObject<T> {
    object.revoke(Slow).unwrap();
    for _ in 0..128 {
        if object.advance(Slow).unwrap() == ObjectProgress::Detached {
            return slot.returned().unwrap().unwrap();
        }
    }
    panic!("Tick custody still retained");
}
