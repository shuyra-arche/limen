//! Drive the original publisher to its prepaid return position.
use super::limen_server::{
    basis::{
        cage::{ObjectProgress, ObjectSlot, Published, ReturnedObject},
        pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
        sign::SignPermit,
    },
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

pub(super) fn root<T>(
    object: &Published<T>,
    supply: &'static PendPool<SignPermit>,
    original: PendId,
) -> PooledRecord<SignPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(supply, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Tick root must remain discoverable");
}

pub(super) fn child(
    supply: &'static PendPool<SignPermit>,
    original: PendId,
) -> PooledRecord<SignPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Tick child must remain discoverable");
}
